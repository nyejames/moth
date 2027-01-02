# Bug reports

A lightweight queue for unresolved bugs and issues discovered during other work or a Correctness audit. Any agent may record an unrelated, non-blocking concern here and return to its task without starting a formal audit. This includes concrete documentation, test, redundancy and efficiency leads found outside the current scope.

Check for an existing entry before adding one. Name where the problem lives, what was observed or looks suspicious and a useful next investigation. Distinguish confirmed defects from unverified hypotheses. Keep the format flexible and the entry short when evidence is limited. Follow [the audit guide](./roadmap/audit-guide.md) for formal audit coverage and findings. Remove an entry in the commit that resolves it.

## Open

### Zed character-literal highlighting breaks after an escaped backslash

User-reported in Zed on 1 January 2027; not independently reproduced. In Moth code such as:

```moth
tok = if {
    case ch is '\\':
        then ~lexer.lex_escape(start_offset)!
    case ch is '[':
        then ~lexer.lex_char_class(start_offset)!
    case ch is '{':
        then ~lexer.lex_repeat(start_offset)!
    case ch is '.':
```

The escaped backslash character literal (`'\\'`) appears to cause highlighting to break at the next apostrophe. The closing apostrophe should terminate the literal, so subsequent clauses and character literals should highlight normally. Suspected cause (unverified): the editor grammar treats the second backslash as escaping the closing apostrophe instead of recognising the two backslashes as a single escaped backslash.

Investigate the shared Moth Tree-sitter character-literal and escape rules and Zed highlight queries/installed grammar. Add a regression covering an escaped backslash directly before its closing quote, followed by ordinary character literals and code; compare native parser/query spans and the actual Zed host. Check VS Code parity if the shared grammar is affected. No compiler defect established. Non-blocking editor-support follow-up.

### Windows recoverable output publication can refuse valid ACLs

Confirmed on native Windows in [Validate 53006494079](https://github.com/nyejames/moth/actions/runs/53006494079) and [Validate 53016413494](https://github.com/nyejames/moth/actions/runs/53016413494) (diagnostic branch `diagnostics/windows-acl-readback-20261231`, second commit `5ff7c1dc6`). The second run passed all 5,108 integration tests but failed 14 unit tests, primarily around recoverable publication and permissions. The isolated hard-link witness confirmed the same NTFS file identity and stable ordered discretionary ACL differences between names with different parent inheritance policies on D-only readback. DACL+policy and independent kernel-D readback agreed in that witness; this does not establish which read is authoritative generally. A separate direct-leaf inheritance/control-flag discrepancy remains unresolved.

Reopen after the full Wasm backend milestone, before beta, as Tier 2 Windows hardening. Investigate the Windows descriptor read/write and inheritance model in `src/build_system/output/platform.rs` and the publication/rollback fixtures in `src/build_system/output/tests/platform_tests.rs`; repeat the exact diagnostic witnesses natively. Preserve ordered access entries, ownership, inheritance/protection, access policy, refused-write and rollback behaviour. Do not select whichever descriptor passes, hide the difference, weaken tests or bypass permission checks. macOS and Linux Tier 1 validation remain required.

### A choice guard may read a copied field after the right-hand call

Unconfirmed HTML-JS trace at `9252abab5`. Given `Packet = (: Data = (id I32, count I32), Idle)` and `n ~= 0`, match `Packet::Data(7, 0)` with `case Data |id as key| if Packet::Data(id = copy key, count = copy n) is reset(~n): then 1` and `else: then 2`. Let `reset` set `n` to 1 and return `Packet::Data(7, 0)`. The [constructor arguments](./docs/custom-types/construction-and-fields.mtf#constructor-arguments) must [take their copies](./docs/functions/calls-and-access.mtf#evaluation-order) before the call.

`src/compiler_frontend/hir/hir_expression.rs:652–670,998–1032` stages `copy n` for reversed fields but can leave it inside the variant in declaration order. `hir_expression/expression_walk.rs:188–226,332–372` retains the expression ID. The guard can emit the call first (`hir_statement/control_flow.rs:612–631`) and JS can read the copy at use (`src/backends/js/value_use.rs:148–162`). This predicts 2 in declaration order and 1 in reverse. Check both orders and a precomputed left operand in `runtime_named_constructor_operand_order`. All three must select 1. A propagated call failure should bypass the fallback.

### Choice equality's once-only test does not count calls

Test gap at `9252abab5`. Both operands in `tests/cases/choice_payload_equality_side_effects_evaluated_once` print `call`. The HTML expectation only checks that `call` and `equal` occur, so it cannot distinguish one call from two or three. Use distinct operand markers and require exact output in order before `equal`.

### Wasm active literal data can exceed the initial memory minimum

Static LIR trace at `9252abab5`, not a source or browser reproduction. `build_emit_plan` in `src/backends/wasm/emit/sections.rs:163–183` raises the minimum for active data only when `StringFromFloat` needs Ryu tables. A default module with `StringPushLiteral` and `StringFromI64` but no float formatting gets one 65,536-byte page. After 32,765 bytes, eight-byte alignment puts the second segment at 32,768. A further 32,769 bytes give an exclusive end of 65,537.

`emit/module.rs` writes the minimum and `emit/data.rs` emits active segments. These load before any helper can grow memory. Check the exact-fit and one-byte-over layouts in `static_data_plan_aligns_all_offsets` against the declared minimum. Module validation alone does not establish successful instantiation.

### The Wasm fast trap reference omits native conversion traps

Documentation discrepancy at `9252abab5`. The [trap contract](./developer-docs/numeric-backend-contract/numeric-backend-contract.mtf#trap-boundary-and-host-instances) says Wasm uses `unreachable`. For fast `/=` on the `I32` minimum divided by `-1`, `src/backends/wasm/emit/instructions.rs:593–621` emits `i32.trunc_f64_s` before the store. `fast_compound_write_back_wasm_trap` expects the conversion trap, unlike `fast_compound_write_back_f32_overflow_trap`. Check whether the wording should apply only to explicit guards. Both stop before the store. No wrong Moth result established.

### Manual host registration accepts reserved Moth function names

Static trace at `9252abab5`, not run. `src/builder/host_conversion.rs:119` checks the shape and case of a manual host function name but not `is_reserved_user_name`. The package exposes the name unchanged. [Reserved-name rules](./docs/language-overview/comments-and-naming.mtf#identifier-validity-and-reserved-names) apply to [names exposed by foreign bindings](./docs/language-overview/comments-and-naming.mtf#required-naming). A direct selection of `if` encounters `IF` where `src/compiler_frontend/headers/dependency_clause_syntax.rs:344` requires `SYMBOL`, before any alias. Extend `finish_rejects_host_signatures_outside_the_v1_profile` to expect `InvalidDefinition` on `if` and `dec01` and acceptance of `select`.

### Optional JS proofs can leave transitive provider calls in emitted private functions

Confirmed on `ed4df2387` and the file-backed binding branch. Put a private wrapper around an imported JS call that uses `@moth/runtime`, and call that wrapper only in a catch handler for a provably safe `I32` addition. The JS emitter omits the handler but still emits the wrapper, so its provider and runtime remain required. This is separate from handlers removed during frontend failure-summary convergence.

Compare `functions_to_emit` and `collect_reachable_blocks` in `src/backends/js/emitter.rs`. Check local and linked functions before changing optional post-proof selection. Keep source checks and target validation independent of that optimisation.

### An equal poll may replay a wildcard change consumed at the successful rebuild cap

- Static trace at `58e0f806d`, not reproduced. If a wildcard member changes after the fifth successful worker reads the directory and a poll reports it before adoption, `run_builds_until_stable` consumes that revision. `WatchSession::finish_build` still queues the earlier listing. The next equal `WatchTrigger::dispatch_poll` can report the same difference again without a new edit.
- Combine the successful cap and equal-scan controls in `src/projects/dev_server/tests/watch_rebuild_tests.rs`. Dispatch the fifth membership edit before adoption, then an equal poll. Check that the consumed edit stays quiet while an independently missed selection, a failed-build repair and a scope change still wake the session.

### Polling misses an invalid marker repair with unchanged length and modification time

- Confirmed by static trace at `d89b8fc25`. After a diagnosed build, replace `x\n` in `examples/@resources.moth` with ` \n`, preserving the original modification time before the next poll. A fresh build accepts the whitespace (`src/build_system/create_project_modules/source_tree_index.rs:1352,2476–2511`). [Invalidation](./build-system-design.md#invalidation) requires recovery without restarting.
- Even a scan that sees the repaired file compares only modification time and length for a regular file (`src/projects/dev_server/watch.rs:657–660,730–738,1507–1508`). With no other change it schedules no retry. The marker recovery test changes length and `same_length_edit_detected_via_timestamp_change` explicitly advances the timestamp.
- Extend the marker recovery case with the original timestamp restored and both metadata fields verified equal. Require polling alone to advance the revision and clear the failure. Check a read-permission-only repair of a regular source under the same fingerprint rule.

### Native watch loss notices may leave the dev server idle

- **Unconfirmed** at `d89b8fc25`. In `src/projects/dev_server/watch.rs:1141–1162,1201–1222,1275–1279`, the registered callback drops errors. With stable config, a pathless rescan notice cannot advance the revision. Polling fallback covers registration failure, not later loss of events.
- Check the locked `notify` backends and replay a local edit burst at the callback boundary. Can a lost input change produce only an error or a pathless rescan notice? A guaranteed subsequent actionable path event would rule out this stale-build scenario. Neither platform delivery nor a missed edit was observed.

### A non-regular root config may block before discovery

Static lead at `45c0d2712`. `src/build_system/project_config.rs` excludes directories but can pass a FIFO to `source_loading.rs` for a blocking read. Compare the selected-package regular-file check. In a bounded Unix child process test an exact `@config.moth` FIFO and a link to it with no writer. Require a typed refusal before any read, retaining the directory default and valid regular-link case.

### A config link may read an excluded directory

Static lead at `45c0d2712`. The root config loader checks containment and recovery names before reading but may follow `@config.moth` to `_private/settings.moth` before `source_tree_index.rs` applies the canonical ancestor exclusion. Compare a visible link, a hidden descendant, a selected `_` root and visible `_settings.moth`. Count reads before accepting settings. The eligibility test concerns ancestors below the selected root, not the leaf.

### A later package input failure may discard an earlier charged diagnostic

Static lead at `45c0d2712`. In `create_project_modules/compilation.rs`, `compile_source_package_inventories` can return `finalize_package_failure` without draining previous diagnosed modules and their source owners. Select independent `alpha` and `beta` builds: an unknown body name in `alpha`, then a missing required `$config` Bool in `beta`. Above a limit of one require both source excerpts exactly once, at one only the admitted error. Check the analogous synthetic-consumer exit, infrastructure dominance and successful-warning suppression.

### An unread template candidate may affect the package error cutoff

Static lead at `45c0d2712`. The package prelude predicate in `create_project_modules/compilation.rs` scans registered source slots, including unused `.mtf` files. Compare two independent failing packages at limit one before and after adding `alpha/notes.mtf`. If the first error switches to `beta`, compare the edge producer with prepared canonical jobs' `contains_moth_template`. Control for a selected `::Content` and a check-only consumer, which still need their providers.

### Late HIR row exhaustion may lose the available producer site

Incidental static lead at `45c0d2712`. `hir/private_failure_lane.rs` generates span-free loads when splitting a known statement. `hir/expression_store.rs` derives the `MOTH-SYNTAX-0037` exhaustion site solely from the new row. Use the test row limit to fail the first propagating split after initial construction. Check `ExpressionRows` at the multiply, no warnings or published result. Keep generated metadata span-free and distinguish exhaustion from allocator failure.

### Distinct ordinary files can claim the same public origin

Reproduced on `45c0d2712` and the generics candidate. In one module, expose two ordinary helpers' same-named `Box` declarations under distinct aliases. Both have the same `Shared` root role and the interface rejects duplicate canonical roots with `MOTH-INFRA-0001`. This differs from `@mod` versus helper exports, which have distinct roles. Check the source collision diagnostic before projection. Do not key origins by ordinary filenames: [public identity](./compiler-design-overview.md) must survive moving a declaration between helpers.

### MON skips the decoded-byte charge for F16 midpoint comparisons

- Static trace at `45c0d2712`. Hypothesis: with `n` a collection of `F16` and `max_decoded_bytes = 16`, `n = [1.00048828125]` succeeds. The unsigned token costs 13 bytes and the field name costs one byte each in parsing, validation and output. In `crates/moth-mon/src/reader.rs:1124-1130,1428-1453`, `validate_fixed` ignores the remaining budget.
- This exact midpoint rounds correctly to 1, but `crates/moth-lexical/src/numeric/binary16.rs:91-98,240-249,268-270,338` also copies 12 authored digits and renders the exact midpoint into another string. The first copy alone would exceed the remaining byte and grows with trailing zeroes. These are separate numeric scratch buffers. The original token charge covers neither. The [MON service contract](./compiler-design-overview.md#publication-and-receiving-contracts) requires charging scratch before allocation.
- Extend `tests/public_api/resources.rs` in `moth-mon` with this midpoint and the same-length `1.00000000000` control. If the extra copies remain, check for `DecodedBudget` at `$.n[0]` over bytes `5..18` before copying. A borrowed comparison with bounded local storage would remove the extra charge. Preserve the lexical tests for rounding on both sides of the tie.

### MON exact-number defaults change after a document round trip

- Static trace at `45c0d2712`. Give field `n` a collection of `Integer` with default `Value::Collection(vec![Value::Integer("1_2".into())])`. Decoding `()` returns the payload `"1_2"`. Encoding that result emits `(n = [1_2])`. Decoding again returns `"12"`. A scale-two `Decimal` default of `"1_2e-2"` likewise becomes `"12e-2"`.
- In `crates/moth-mon/src/schema.rs:612-615,764-777,1078-1089` preparation validates normalised text but stores and expands the original spelling. `writer.rs:125-126,328-331` emits it verbatim. `reader.rs:1472-1530` returns the normalised spelling for explicit data. The magnitude survives and MON allows different output bytes, but the two decoded Rust values compare unequal. The [numeric handoff](./compiler-data-layout-design.md#retained-numeric-text-and-local-escape-decoding) specifies normalised exact reader results.
- Extend `crates/moth-mon/tests/public_api/numeric.rs` to compare omitted, explicitly supplied and re-decoded values under one prepared schema. Check normalisation at default completion, retaining sign, scale, exponent spelling and rejection of misplaced separators. The same values without separators already agree.

### An oversized MON input can produce a span ending inside a UTF-8 character

- Static trace at `45c0d2712`. On a 64-bit host, consider valid text consisting of 2³¹ copies of `é` (2³² bytes). Both public readers correctly reject it with `InputBudget`, even under the default limit. In `crates/moth-mon/src/reader.rs:30-35,72-78,101-105`, `span_end` clips the end to `u32::MAX`. That odd offset splits the last two-byte character, so `str::get` cannot recover the excerpt from the original text.
- The length check prevents integer wrap but cannot make this an [exact UTF-8 span](./compiler-data-layout-design.md#mon-spans-without-compiler-identity). Check the span decision with synthetic lengths at and above `u32::MAX` without allocating a large input. Use the existing absent-span case if the full range cannot be represented. Preserve the whole span for representable oversized inputs and the byte check before UTF-8 validation.

### MON diagnoses a bare first sequence item as a map key

- Incidental Diagnostics lead, static trace at `45c0d2712`. For a collection of `I32`, `n = [other]` gives `InvalidMapKey` at `$.n[0]`, while `n = [1, other]` gives `UnexpectedToken` at `$.n[1]`. Both rejections are correct. In `crates/moth-mon/src/reader.rs:750-764,826-853` the first item always enters `parse_map_key`, which rejects the name before checking for a direct arrow.
- Compare both sequence positions with `n = [other -> 1]` in `rejects_bare_names_as_map_keys`. Keep the map-specific failure for the actual key and check the name span and index in each case.

### Retained map key conflicts point at the map declaration

- Unverified as a design question. `run {-> Bool: key ~= "Rob" table ~[String -> I32] = ["Huw" -> 4] ~table.set(key, 5) catch: ; ~key.push('!') return table.contains("Rob")}` reports `MOTH-BORROW-0007` at the push with the secondary label "earlier conflicting access here" on the `table` declaration. The insertion that retained `key` is the `set` call. `text_collection_copied_map_key_rejected` instead names the retained key. Check which retained-key path chooses the declaration site.

### HIR lowering of a wide folded constant grows faster than its width

Measured lead, cause unverified. With release `timers` builds, `frontend.hir` for a module constant of 1,024 and 4,096 strings rises from 0.5 to 4.5 ms on both `fe87d5d5a` and the Phase 7 candidate. A folded map of 1,024 and 4,096 entries rises from 1.7 to 15.7 ms. Constant payload lowering in `hir_statement/declarations.rs` is linear, so profile the rest of HIR construction for that module before changing it.

### Nested ordinary calls can revisit an already dynamic prefix

Unmeasured structural lead from Phase 5 staging review. Trace `read {n I32 -> I32: return wrap(wrap(wrap(n + one())))}` with runtime `wrap` and const `one` through `const_execution/rewrite.rs::complete` and `const_eval::constant_fold`. Distinguish source calls that cannot fold from host, Dec, multi-result and provenance obligations. Compare visited operands before changing any wider policy.

### Timer tests can report `CollectorBusy` under the parallel gate

- `projects::check::tests::config_ast_timers_use_dedicated_identities` panicked with `CollectorBusy` in a parallel gate and passed in isolation. The test already acquires `lock_instrumentation_tests`.
- `check_only_provider_discovery_does_not_change_the_canonical_artefact` used to call `run_build_command` twice without the shared lock. It now holds the lock across both builds and the intervening check. The competing session in the original failure is unknown. Parallel stress remains unverified; if this recurs, identify the active session in the failing process.

### Receiver-dependent template operands need an operand draft

- The parser looks ahead over existing tokens to tell a complete insert operand from an ordinary expression. The lookahead carries the classified key through grouping and insert-only body wrappers; the parser still parses the operand once, and routing still owns validation and presence.
- Whole empty slot arguments now use the selected store-or-splice receiver just like empty body arguments. Nested literal entries must still wait for sibling evidence. Preserve both behaviours when changing receiver intake.
- A receiver-owned operand draft, or deferred literal recipes covering empty and nonnumeric entries, would remove parse-time lending. `apply_head_receiver` and `type_arguments` now take `&mut TypeEnvironment` and a mutable TIR store. Expression replay also needs mutable expression and const services and can re-enter the TIR store. Separate those lifetimes before moving operand selection to routing.

### Generic capture treats a body-local record label as a module reference

- Originally confirmed with `ready #[I32] = [:[from]]` followed by `read type T {unused T -> String:`, `held #= (ready = "RD")`, `return held.ready` and `}`. The generic body captured the unrelated module wrapper and reported `MOTH-RULE-0052`.
- Syntax Phase 8 made typed wrappers publishable, so that repro now succeeds. The over-capture remains. `stable_body_symbol_names` (`src/compiler_frontend/ast/generic_functions/materialisation/semantic_closure.rs:310-325`) collects every symbol not preceded by `.`, so the label still selects and freezes the module constant into the sidecar. Select only names that resolve as references.

### Captured open wrappers keep no declaration sites

Syntax Phase 8 publishes each exported template's declaration and slot sites, so an imported wrapper's mismatch labels its donor slot. A wrapper frozen into a generic sidecar or a captured content file is materialised with `materialize_owned_const_template(.., None, ..)` (`src/compiler_frontend/ast/file_value_resolution.rs`), and a generic sidecar constant goes through `convert_const_value_to_folded_value`, which drops sites. A mismatch raised against such a rebuilt wrapper would carry a label with no site. Generic definition checks catch the obvious cases first, so whether a specialised application can reach this is unverified. The fix is to carry the sites beside the sidecar constant.

### Runtime borrow validation slows sharply with nested ordered constructions

- Confirmed during the V4.3a r3 audit. At depth 12, borrow validation exceeded 1.5 s on base `db667b80b` when the construction had an explicit receiver. AST replay did not account for the slowdown.
- The typed baseline repro in debug `moth check --terse` is `probe {n I64 -> I32:` followed by `items [I64] = [:[:[:[:[:[:[:[:[:[:[:[:[n]]]]]]]]]]]]]`, `return items.length()` and the closing `}`.
- A slot-free probe on `d67d73cfb` shows the same scaling with repeated runtime loops. In `@entry.moth` declare `rows {r [I32], rs [[I32]] -> [[I32]]: return [r, ..rs]}`. In one `~[:...]` body repeat `[loop rows([1, 2], [[3], [4, 5]]) |row|:([loop row |cell|:[cell]])]` two, four or eight times. Isolated debug checks took 167 ms, 1.89 s and more than 6 s, respectively. A larger slot-free fragment used to compare S17 lowering spent 460 ms in borrow convergence and took 570 ms end-to-end on the base compiler. Inspect how returned collection aliases interact with successive loop joins.
- Slot loops used to add far more of this growth than ordinary loops. Each one copied its source twice, and a constant step kept runtime zero and direction branches. With both removed, `w #String = [loop from [String] by 2 |x|:[x]]` applied as `[:[w:[values]]|[w:[values]]|[w:[values]]|[w:[values]]]` in one function takes 48 ms in a release check rather than 6.4 s. Without a step, or with `by 1`, it takes about 14 ms rather than 415 ms.
- The shared growth remains. Ordinary loops over a fresh `[..values]` with `by 2` take 61 ms for four in one expression, 440 ms for five and 3.1 s for six. The matching slot loops take 48 ms, 315 ms and 2.2 s. Loops over `values` itself stay flat, and so do applications in separate statements.
- A debug profile spends all its time in `stabilize_call_metadata_attributed`, mostly in `BorrowChecker::evaluate_sparse_replay`. It replays each distinct borrow state separately until the function boundary. Each loop in the expression probably multiplies those states. Merging them could lose alias facts, so a fix needs its own design and soundness tests.

The same-source receiverless timings used the following declaration and 100 copies of `f0` with distinct names.

```moth
take {n I64:}
f0 {:
    n = 3
    items = [:[:[:[:[:[:[:[:[:[:[:[:[n]]]]]]]]]]]]]
    take(n)
}
```

| Probe | Base wall time | V4.3a r2 wall time |
| --- | ---: | ---: |
| Const late-width nesting, 3 / 6 / 12 levels | 0.086 / 0.083 / 0.131 s | 0.069 / 0.084 / 0.121 s |
| Const structural controls, 3 / 6 / 12 levels | 0.063 / 0.081 / 0.143 s | 0.055 / 0.059 / 0.076 s |
| Declared ordered body, 2,000 children | 0.066 s | 0.066 s |
| Receiverless body, 2,000 children | 0.076 s | 0.066 s |
| Runtime late-width nesting, 3 / 6 / 12 levels | 0.030 / 0.031 / 0.032 s | 0.033 / 0.074 / >1 s |

The base renders the receiverless probes as text. Those rows compare the same source, not the same result type. Check how nested collection materialisation grows the borrow validator's input on the explicitly typed probe.

- Repeated catches inside collection loops grow faster still. Found during the 8B slot loop work and reproduced on `9dcc0cff7`. Debug `moth check --terse` on a function `probe {matrix [[I32]] -> String:` holding two, four or six distinct copies of `first [I32] = [loop matrix |row|:[row.get(0) catch then 0]]` took 0.05 s, 0.83 s and 35.6 s. The same count of plain mapping loops stayed near 0.1 s at four copies. Profile which validation stage owns the growth before changing it.
- Runtime slot loop applications compound the same growth. `slot_loop_local` was split into several functions after one function which built three `[String]` values with ordinary loops and returned `[:[cells:[a]]|[cells:[b]]|[cells:[c]]]` took about 20 s to check. A reconstruction of that shape now takes 63 ms in a release check, down from 1.8 s before the lowering change, or 324 ms with `by 2`, down from 14.7 s.

### JavaScript text may allocate cells on a final named handoff

- Found in the V4.1 r5 storage audit. Each named form below makes four text cells over three iterations. Inline the template or put it directly in the `if` branches and the builder needs no cells. The existing optional-transfer facts do not prove either named handoff, so lowering keeps the conservative storage class to preserve sharing.

```moth
id {value String -> String:
    return value
}
named_call {n I32 -> String:
    out ~= ""
    loop 0 to n:
        new_text = [:x[out]]
        ~out = id(new_text)
    ;
    return out
}
named_branch {n I32, flag Bool -> String:
    out ~= ""
    loop 0 to n:
        new_text = [:x[out]]
        ~out = if flag then new_text else new_text
    ;
    return out
}
~[:[named_call(3)]|[named_branch(3, true)]]
```

Replace the two loop bodies with `~out = id([:x[out]])` and `~out = if flag then [:x[out]] else [:x[out]]`, respectively.

### A call may conservatively keep a map key live across its last use

- A mutable call must preserve a retained map key if the caller or callee may still look it up. The checker does not yet distinguish the order of key observations and writes inside a callee. It therefore rejects `edit(~owned, seed)` below even though `contains` runs before the mutation and the caller never uses the table again. Ordered key-observation summaries could distinguish this from the unsafe reversed order.

```moth
Graph = |text String, table [String -> I32]|
edit {graph ~Graph, seed String -> Bool:
    found = graph.table.contains(seed)
    ~graph.text.push('!')
    return found
}
run {seed String -> String:
    key = [..seed]
    graph = Graph(key, [key -> 1])
    owned ~= copy graph
    found = edit(~owned, seed)
    return [:[found]/[owned.text]]
}
~[:[run("Hi")]]
```

The checker also assumes a callee may read keys whenever it receives the map. It rejects each call below even though `count` reads only the entry count and `ignore` reads nothing. A helper that only clears the map has the same gap. A per-parameter key-observation summary could rule out those reads without requiring ordering information for these helpers.

```moth
Graph = |text String, table [String -> I32]|
count {table [String -> I32] -> I32:
    return table.length
}
ignore {table [String -> I32]:
}
run {seed String -> I32:
    key = [..seed]
    graph = Graph(key, [key -> 1])
    owned ~= copy graph
    ~owned.text.push('!')
    ignore(owned.table)
    return count(owned.table)
}
~[:[run("Hi")]]
```

Remove either call to reproduce the rejection with the other one alone. If you remove `count`, return `0` instead.

### Disjoint edits check unrelated locals when an allocation edge exists

In `transfer/access/conflicts.rs`, `matches_plain_origin` accepts every live plain local with nonempty value roots once the state has any allocation edge. Final borrow validation still runs the full overlap test for each candidate. This is conservative but can make a run of disjoint edits quadratic.

For example, repeat each numbered line below for `0` through `255`, keeping the five groups in order. Include every `readN` in the returned template so the tables stay live through the edits.

```moth
run {seed String -> String:
    key0 = [..seed]
    tab0 = [key0 -> 0]
    edit0 ~= [..seed]
    ~edit0.push('!')
    read0 = tab0.contains(seed)
    return [:[read0]]
}
~[:[run("Hi")]]
```

On Darwin arm64 with a debug compiler, 256 text keys produced 66,817 overlap calls and 413 ms in final borrow validation. The scalar-key control produced 769 calls and 64 ms. Non-text edges already trigger the same fallback on `f6fc85d51`: 64 `tabN [[I32]] = [keyN]` bindings, with `keyN [I32] = [seed]`, independent `[I32]` pushes and later `tabN.length()` reads produced 4,161 overlap calls, versus 65 with flat `[I32]` bindings holding scalar keys. Investigate indexing alias candidates by reachable allocation and retaining the existing fallback where provenance is incomplete.

### Const freeze comment conflates access and result type validation

- Found: Syntax Phase 0 Comments audit at `c62a51bbd` (AUD-0091). `freeze_live_values` in `src/compiler_frontend/ast/const_values/const_execution/values.rs` checks live access before staging, but validates ordered result types during staging, before publication.
- Verify: `shared_result_validator_refuses_invalid_live_and_staged_slots_without_publishing` exercises the valid-access, mistyped-result path. Correct the comment in a separate const-execution change; no behavior failure was found.

### Scaffold confirmation prompts treat invalid yes/no input as No

- Unchanged UX lead retained when the scaffold EOF bug was fixed.
- Where: `TerminalPrompt::confirm` in `crates/moth-cli/src/scaffold/prompt.rs`.
- Observed: any response other than `y` or `yes` (case-insensitive) returns `Ok(false)`. Consider reporting an invalid answer rather than silently treating a typo as No.

### Duplicate-declaration label wording resolves the primary site per label

- Found: frontend preparation merge QA pass, 2026-12. Read from source; not measured.
- Where: `resolved_labels` in `src/compiler_frontend/compiler_messages/render/subject.rs`.
- Observed: the same-source ordering check for a `PreviousDeclaration` label calls `context.site_position(primary_site)` once per comparable label, rebuilding that site's display path and line geometry, while terminal and dev-server rendering already resolve the primary site before formatting labels.
- Investigate: pass the resolved primary position into label rendering so the wording check does not repeat that work. Measure only if a duplicate-declaration report with many comparable labels becomes common.

### Dependency order for extended spans follows target declaration order

- Found: 2026-12 shared frontend preparation, Task 1 fact-key review; narrowed in Task 5.
- Where: Stage 3 hands each owner's prerequisites to `const_declaration_schedule.rs` in target declaration order, because `Header.local_ordering_hints` is a hash set and `module_dependencies.rs` sorts by `(source_order, path_text, hint_span_order_range(site))`. The scheduler orders a dependency group by inline byte range with a `(u32::MAX, u32::MAX)` fallback for extended spans.
- Status: the recorded `Holder = (n I32 = right + left)` field-default witness is resolved by Task 3B because constant operands now defer until `parse_signature_default_expression` parses `right + left` directly (verified with >4 MiB padding in `task_5_extended_span_dependency_order_follows_authored_order`). On non-default module constants (`first #I32 = right + left` with `left` then `right` declared after `first`, both inline and padded >4.4 MiB), both inline and extended runs report `right` then `left` identically (same-file forward constant reference diagnostics preserve authored order). On forward const functions (`first #= right() + left()` with `left` before `right`), both inline and >4.4 MiB padded runs report `left` identically (target declaration order). No inline-vs-extended discrepancy reproduced, so Stage 3 was left unchanged.
- Investigate: if extended-span module-constant diagnostic ordering becomes important, carry authored occurrence order from hint producers through the Stage 3 handoff without a per-insertion scan.

### Repeated reads of a wide runtime template take longer during AST emission

- Found: V4.4 audit r10. In an ordinary function `render {seed String -> String: ...}`, bind `line` to a text template containing 220 repetitions of `x[seed]`, then return a text template containing 220 `[line]` reads. Render the result of `render("z")` at entry.
- Observed: six alternating warm `moth check --terse` runs per locked debug build with `detailed_timers`, comparing V4.3b (`90439221b`) with V4.4, increased the median from 185.390 ms to 195.020 ms. AST emission rose from 122.104 ms to 130.373 ms; HIR and borrow convergence were essentially unchanged. The one-wide-read and repeated-narrow-read controls rose by 0.420 ms and 0.270 ms respectively in AST emission.
- Investigate: profile repeated wide-template intake and emission to isolate the extra AST work. A separate A/B build bypassing the runtime binding's storage verdict lookup did not recover the cost.

### Dev server snapshot containment checks and reads symlink targets by name

- Found: dev-server symlink containment fix review, 2026-11. Confirmed by code trace; requires a concurrent writer inside the output root, so stable trees are contained.
- Where: `capture_served_artifacts` in `src/projects/dev_server/build_loop.rs` canonicalises a symlink target, checks it is inside the output root, then reopens the target by path.
- Observed: if capture pauses after verifying a contained alias, the alias is retargeted to another contained file and its former target is replaced by an out-of-root symlink, the reopen publishes the external bytes under the alias's HTTP key. The directory branch also checks and reopens by name. An unowned hard link to an external file is served in both the old and new code; path containment cannot distinguish it.
- Investigate: anchor traversal at the verified output-root handle and open entries beneath it (openat with no-follow semantics, or a capability-style filesystem crate), then read the same handles. This needs platform-specific APIs or a new dependency, so decide the approach before implementing. Decide separately whether hard links to external files are inside the boundary.

### Repeated work in single-file namespace validation

- Found: Core/Builder package namespace and config filename final review, 2026-11.
- Where: `ModuleNamespaceSet::for_single_file` in `src/build_system/create_project_modules/module_namespace/mod.rs` and `single_file_namespace_inventory` / `eligible_child_directories` in `src/build_system/create_project_modules/source_tree_index.rs`.
- Observed: a selected `@entry.moth` or `@mod.moth` builds a `ProjectModuleGraph` and project namespaces only to validate reserved-root claims, then discards them. The registered-prefix collision probe for an ordinary selected file can list the same parent directories again for each registered source package prefix. No user-visible cost has been measured.
- Investigate only if measurements show a material cost. Bounded single-file mode uses the graph and namespaces to validate reserved-root claims, then discards them. Later synthetic traversal resolves dependencies from inventory keys and filesystem facts, so there are no later project namespaces to reuse. For ordinary files, the prefix probe already shares the root listing. Measure repeated listings below that root before grouping prefixes by shared parents.

### Projected alias write targets keep the holder cell as a conservative identity

- Found: borrow-checker projected-alias corrections, 2026-11. Two parts with different origins: the fresh-holder rejection (`holder ~= Pair(...)`) predates this branch, while the value-backed rejection (`holder ~= same_pair(original)`) is a precision regression this branch accepts in exchange for soundness. The baseline accepted it only because its shared-access scan ignored projected write targets, the same gap that made scalar write-through unsound.
- Where: `mutable_alias_write_targets_from_expression` in `src/compiler_frontend/analysis/borrow_checker/transfer/access.rs`. A projected mutable alias targets the union of the holder's designated cells (the pre-correction identity) and the containing allocation roots observed at binding time. A freshly built allocation has no older root: its identity is encoded as the holder cell or as empty provenance, and that identity cannot be transported precisely through joins, whole-binding alias chains, calls or scope exits.
- Observed: `holder ~= Pair({1}, {0}); writer ~= holder.first; ~holder = Pair({2}, {3}); read = holder.first.length(); return read + writer.length()` is rejected with MOTH-BORROW-0003 even though `writer` observes the old allocation and the read observes the replacement. The value-backed form `holder ~= same_pair(original)` is rejected the same way when the rebound holder is read before the final writer read (`mutable_projected_alias_rebound_holder_while_writer_live_rejected`). Allocation-root-only targets accepted unsafe programs wherever the fresh alternative was lost: a join (`mutable_projected_alias_join_fresh_alternative_rejected`), a whole-binding alias transport (`mutable_projected_alias_join_alias_chain_rejected`), a loop back edge (`mutable_projected_alias_loop_back_edge_rejected`) and a scope exit (`mutable_projected_alias_scope_exit_conflict_rejected`). Those rejection cases are now pinned in debug and release. A projection that is only read after the rebind, with no live mutable alias, still passes (`projected_alias_survives_source_rebinding_accepted`).
- Investigate: represent a freshly built allocation as an explicit transported root, for example a generation carried with the projected referent, so targets can stay allocation-rooted through joins, alias chains, calls and scope exits. Then drop the holder-cell union and restore the accepted F1 shape.

### JavaScript function symbol construction repeatedly searches identity maps

- Found: 2026-12 audit sweep (AUD-0029 lead). The repeated scans are confirmed, and their cost is unmeasured.
- Where: `build_function_symbols` in `src/backends/js/symbols.rs`.
- Observed: for each emitted function the emitter can scan the public, module-private and generated identity maps. The build boundary supplies stable names for all generated sidecars on supported production paths.
- Investigate: measure symbol construction on a large module before deciding whether to reuse an existing reverse lookup. Preserve stable generated names across module boundaries and the order of fallback name allocation.

### JS structured lowering omits plain `Relational` patterns

- Found: 2026-12 audit sweep (AUD-0029 lead). Confirmed by source trace with unmeasured performance cost.
- Where: the structured-lowering pattern allow-list in `src/backends/js/js_function.rs`.
- Observed: ordinary relational patterns take the dispatcher. Both paths use the same condition lowerer, and the ordinary `match_relational_int` integration case passes.
- Investigate: measure comparable acyclic numeric matches before changing dispatch strategy. Preserve comparison types, guard ordering and fallthrough.

### Cold generic span checks can run before their source owner is available

- Found: follow-up to AUD-0049 during the installed-donor span fix. Confirmed by source trace.
- Where: `generate_hir_with_owner` in `src/compiler_frontend/pipeline.rs` and `ConstraintUniverse::verify` in `src/compiler_frontend/hir/constraint_verification.rs`. The declaring handle can be uninstalled during a cold cross-package build. Stage 0 also assembles final extended-span tables after base semantic compilation.
- Observed by trace: both callers reduce an uninstalled declaring handle to an absent context, then use the requester's source database. The requester's compact IDs cannot identify the donor's source. A live database can also own a source slot before its extended rows are available.
- Investigate: supply the exact declaring source resolver and its extended span tables when HIR and constraint checks consume them. Add a cold cross-package control with donor-authored extended spans. The loaded-donor regression proves the resolver honours an owner once supplied.

### Type display snapshots can render a raw `TypeId(N)`

- Found: 2026-12 audit sweep (AUD-0045 and AUD-0047 leads). A remediation source trace in 2026-12 found no production witness.
- Where: `TypeDisplaySnapshotBuilder::display_top_level` in `compiler_messages/diagnostic_types/type_display_snapshot_builder.rs` records an `UnresolvedTypeId` display record when a capture has no environment or the environment lacks the ID. Capture still rewrites the draft to a valid `TypeDisplayId`, and `display_for_render` in `type_display_snapshot.rs` prints the retained number as `TypeId(N)`.
- Observed: data-layout `Snapshot algorithm` says renderers never fall back to printing an internal numeric ID. Unit tests pin the fallback spelling: `captured_unresolved_type_ids_preserve_their_raw_spelling`, `diagnosed_owner_without_a_type_environment_keeps_unresolved_type_ids`, the snapshot-builder unresolved-root test and the `frontend_pipeline_tests` deferred catch check that compacts a `MOTH-RULE-0051` draft without an environment.
- Trace: production code reaches `prepare_draft` only through the `PreparedDiagnosticBatch` capture APIs and `PreparedFailure::capture_diagnosed`. The traced environment-free production captures hold config, discovery, route, path, capacity, Never-proof cycle and recursive-instantiation drafts. None of those drafts sets a type fact, pending type slot, typed label or substitution. Capture uses each typed draft's owning module or sidecar environment, which seeds builtins and resolves inherited IDs. Integration guards in `compilation_tests` and `package_materialisation_tests` assert no `TypeId(` in published warnings and generated-body failures.
- Next: decide whether to reject an unresolved typed capture or amend the contract to allow the fallback spelling. Any change to the fallback updates the pinned tests. A rejection without a guard proof belongs in the infrastructure lane.

### Diagnostic bag capture can accept an unchecked path table

- Found: 2026-12 audit sweep (AUD-0045 leads). Remediation in 2026-12 moved the three remaining production callers that supplied a path table to `capture_from_bag` onto checked capture.
- Where: the `path_table` parameter of `PreparedDiagnosticBatch::capture_from_bag` in `compiler_messages/prepared_batch.rs`.
- Observed: route publication, package-cycle and module-cycle reporting now capture through `PreparedFailure::capture_diagnosed`, so a pairing failure stays in the infrastructure lane. No production caller supplies a path table to `capture_from_bag`. Seventeen test call sites and one forwarding test helper still do, and the parameter isn't test-gated.
- Investigate: migrate those tests to `capture_with_required_paths` and remove the parameter.

### Remapping a frozen path table changes its root placeholder

Static invariant discrepancy at `9252abab5`. The [dense path table](./compiler-data-layout-design.md#dense-path-table) leaves the root component uninterpreted. `src/compiler_frontend/symbols/path_interner/frozen.rs:188–195,241–269` remaps it and compares it in `PathTable::eq`. The full merge in `src/compiler_frontend/compiler_messages/diagnostics/boundary_accumulator.rs:438–447` takes a donor with one child and only the string `leaf` into a table containing only `pad`. Both the root placeholder and child move from 0 to 1. Building the same path directly leaves the root at 0 and the child at 1. The tables compare unequal solely on the placeholder. Check equality separately from visible paths: `try_component(ROOT)` hides the difference. No incorrect lookup is established.

### Reversed preparation chunks do not test declaration path numbering

Test gap at `9252abab5`. `src/build_system/tests/module_preparation_tests.rs:1687,2188` checks file order and leaf membership. Output slots restore file order independently of the chunk sort in `create_project_modules/module_preparation.rs:860`. Compare each numbered constant's `PathId`, parent and leaf across normal and reversed merges from identical bases. The current merge sorts the chunks.

### The path component remap test keeps the worker's string ID unchanged

Test gap at `9252abab5`. In `src/compiler_frontend/symbols/path_interner/tests.rs:576`, `string_ids_remap_during_path_merge` assigns `base` index 0 and the new component index 1 in both tables. Add a destination-only string after the fork without adding a path. Check that the component ID changes while the path number and resolved spelling stay the same.

### Some diagnostic family facts have no production reader

- Found: 2026-12 audit sweep (AUD-0047 lead).
- Where: `UnknownNamespaceMember.namespace_kind`/`member_role`, `NestedDependencyTraversal.record_name` and `InvalidDependencyClause.clause_kind`; renderers discard them with `let _ =` in `render/declarations.rs:742` and `render/import_config.rs:1116`, `:1185`.
- Investigate: whether retaining facts only for test assertions is intended family policy.

### Dependency path validation edge cases

- Found: 2026-12 audit sweep (AUD-0051 and AUD-0052 leads, plus a verifier lead). Unverified.
- Where: `resolve_provider_prefix_to_canonical_path` in `src/build_system/create_project_modules/discovery_provider_imports.rs:228-288`; `validate_dependency_case_sensitivity` in `src/compiler_frontend/paths/dependency_resolution.rs:111-184`; source-kind derivation in `src/compiler_frontend/paths/path_resolution.rs:287-303`; `CompileTimePathBase::EntryRoot` in `path_resolution.rs::resolve_path_base` and `discovery_provider_imports.rs`.
- Observed: provider prefixes call only `validate_dependency_boundary`, though the doc claims normal case rules apply. Exact component comparison would likely report a same-depth symlink alias as `CaseMismatch`. A `.moth` candidate symlinked to a non-source file would yield an `InfrastructureFailure` for user-authored layout. `EntryRoot` carries the entry root in one producer and a module root in the other, and the label feeds escape-reason selection.
- Investigate: wrong-case provider prefixes on a case-insensitive filesystem, a symlinked helper and a symlink to a non-source file in test projects, then check the failure-lane contract.

### Completed interfaces rely on producer ordering

- Found: AUD-0056 follow-up, 2026-12. No current incorrect lookup reproduced.
- Where: declaration lookup in `src/compiler_frontend/public_interface/model.rs` uses stable origin order. Closure sorts the completed interface, and the direct `@project` producer sorts its same-module constant origins by name. Publication checks duplicates and explicitly checks ordering for call descriptors.
- Investigate: if another completed producer is introduced, consider checking the stable order at publication without restricting the transient closure input. The external-package helper re-export probe passed through SDK compilation and rendered its aliased value.

### HIR catch merge inputs

- Found: 2026-12 audit sweep (AUD-0057 lead). The effect on merge inputs remains unverified.
- Where: `hir/hir_expression/fallible/catch.rs`.
- Observed: catch success feeds merge temps directly. `ThenValue` materializes Place-kind results before its merge.
- Investigate: find a fallible protected expression that produces a Place-kind success result. Keep the loop-pruning performance finding AUD-0058-F03 separate.

### Stale comments found outside audited Comments areas

- Found: 2026-12 audit sweep (leads from several Redundancy and Style runs and their verifiers). Each was observed against current code unless marked.
- Where and observed:
  - `src/builder/tests/host_requirements_tests.rs:24` calls `project_name` mandatory. [Project settings](./build-system-design.md#project-settings) make it optional. Setting it explicitly avoids deriving a name from the temporary directory.
  - `src/backends/wasm/hir_to_lir/function.rs:248-249` justifies scanning for blocks by non-compacted ids (unverified).
  - `src/build_system/build.rs:1529-1551` gives `PackageAssembly` an `allow(dead_code)` reason that `src/builder/host_requirements.rs` contradicts.
  - `crates/lappet/src/runtime/resource.rs:169-174` calls a `ResourceTable::get` borrow conflict unreachable; a crate-private host function calling `get` inside `with_access` reaches it and is misreported as `NotLive` (low value).
- Investigate: fix in a Comments task for the owning area, or in the change that next touches each file.

### A trait requirement accepts a mistyped default on a callback's input

- Found: 2026-12 post-closures hardening review. It predates that work.
- Where: trait requirement resolution in `src/compiler_frontend/ast/module_ast/environment/traits.rs`.
- Observed: `w {This, f {n This = "a" -> I32} -> I32}` is accepted, conforms and runs. The default has no effect, because only the selected method calls the callback.
- Investigate: refuse defaults there, as a requirement's own parameters already do, or validate them.

### Some generic-dependent defaults report the wrong cause

- Found: 2026-12 post-closures hardening review. It predates that work.
- Where: `signature_member_to_unresolved_type_declaration` in `src/compiler_frontend/ast/statements/functions.rs`, which parses a default before its generic type resolves.
- Observed: `x T? = none` reports `MOTH-RULE-0053` and suggests the optional annotation it already has. `x [T] = []` and `x [String -> T] = [->]` report `MOTH-TYPE-0002`. `x T = 2` reports the real cause, that a default can't depend on a generic parameter.
- Investigate: refuse the default before parsing it.

### A field default can't project from a constructor over a constant call

- Found: 2026-12 post-closures hardening.
- Where: numeric completion of a field default, `complete_numeric_initializer` in `src/compiler_frontend/ast/statements/numeric_body_completion.rs`.
- Observed: with `P = (v I32)` and a const function `k`, `Z = (x I32 = P(k(1)).v)` is refused, although a constant and a parameter default both fold it.
- Investigate: fold the field read once the constructor's numbers are settled.

### Const functions accept an optional map in a value slot

- Found: 2026-12 value slots slice 2.
- Where: `RoutedSlotArgument::member_role` in `src/compiler_frontend/ast/templates/tir/slot_layout.rs`.
- Observed: with `w #[[String -> I32]?] = [:[from r [String -> I32]?]]`, a const function can declare `v = [w, [in r, m]]` for a map parameter `m`. The same function with a non-optional map slot is rejected at its definition.
- Investigate: check the type inside the option without rejecting an explicit `none`.

### A constant refuses an `Error` which a template folds

- Found: 2026-12 value slots slice 5. It predates value slots.
- Where: constant declarations against const template heads.
- Observed: `x #= Error("abc").message` reports `MOTH-RULE-0053`, because `Error` isn't a constant. `[: [Error("abc").message]]` folds, and so does `[in version, Error("abc").message]` in `@config.moth`.
- Investigate: which rule is right, then apply it in both positions.

### A constant map infers different value types depending on entry order

- Confirmed on `64fbe4577` with `moth check --terse`, using that revision's `=` map separator. The arrow form below reproduces it after the separator change. With a const function `half` taking `I32` and returning `F64`, `values #= ["a" -> 1, "b" -> half(3)]` reports `MOTH-TYPE-0001`: expected `I32`, found `F64`. Swapping the two entries passes.
- Investigate numeric evidence between map values independently of key typing and duplicate-key checks. The collection change covers ordered elements only.

### An inferred collection from an `if` loses its `get` method

- Confirmed on `64fbe4577` with `moth check --terse`. In `first {ready Bool -> I32: ...}`, bind `items = if ready then [0] else [1]` and `return items.get(0) catch then -1`. The compiler reports `MOTH-RULE-0048` at `get`: "Property or method 'get' not found for '[I32]'." No template is involved.
- Both `items [I32] = if ready then [0] else [1]` and `items = [0]` pass with the same return.
- Investigate whether the inferred binding retains the collection shape of its deferred branches. `retained_known_shape` in `src/compiler_frontend/ast/numeric_construction.rs` returns no shape for a deferred value block.

### The watch backends disagree about files below an editor-suffixed directory

- Found while fixing the dev server watches, by source trace. A change to `scratch.tmp/note.txt` rebuilds under notify, because `WatchScope::path_interest` in `src/projects/dev_server/watch.rs` checks only the final name. Polling stays quiet, because its scan passes the directory's suffix down. Both behaved this way before.
- Neither side is clearly right. A source module below such a directory needs a rebuild, and polling misses it unless a file path selects it. Decide whether an editor suffix on a directory should count at all, then share one rule and extend `unselected_editor_directory_does_not_disturb_polling` to notify.

### A nested receiver call can block a second append to a sibling collection

Reproduced on `d8169e482` with `moth check --terse`. The second `~buffer.append()` reports `MOTH-BORROW-0007` on `buffer`, without identifying the read-only child. Reduced from a CSV reader's nested snapshots. No loop or spread is needed.

```moth
Buffer = (fields [I32] = [], rows [[I32]] = [])

add {
    this ~Buffer
:
    ~this.fields.push(1)
}

append {
    this ~Buffer
:
    ~this.add()
    row = [2]
    ~this.rows.push(row)
}

buffer ~= Buffer()
~buffer.append()
~buffer.append()
```

Either inlining `~this.fields.push(1)` in place of `~this.add()` or passing `[2]` directly to `push` makes both calls pass. Calling `add` instead of `append` the second time also passes. Storing a named row can retain it read-only, but neither push edits an existing row.

Suspected loss of precision. Compare the permission requirements for the two versions of `append` in `src/compiler_frontend/analysis/borrow_checker/transfer/access/call_match.rs`. Trace `account_permissions` and `visit_permission_restrictions` against the receiver after the first call. Check whether composing `add` widens a write to collection structure into a write to existing elements. Preserve rejection of actual read-only child edits. If conservative rejection is necessary, identify the field and required write in the diagnostic.

### Symbolic comparisons after calls can suggest assignment or propagation

Confirmed diagnostic defects on `d8169e482` with `moth check --terse`.

- With `items [I32] = [1]`, `if items.length() == 0 { io.line("empty") }` reports `MOTH-RULE-0044` at `length` and suggests a mutable binding. With `items = [1]` the same condition correctly suggests `is`.
- For an infallible function returning `I32`, `if get_count() != 0 { io.line("ok") }` reports `MOTH-RULE-0051` about postfix propagation. Comparing a local with `!=` correctly suggests `is not`.

Check the temporary assignment guard in `src/compiler_frontend/ast/field_access/parse_chain.rs` and the infallible call path in `ast/expressions/function_calls.rs::finish_function_call_expression`. Give the existing adjacent-operator check in `syntax_errors/expression_position.rs` priority. Extend `diagnostic_expression_double_equal` and `diagnostic_expression_bang_equal` to require `MOTH-SYNTAX-0031` at the complete operator. Preserve genuine assignment, propagation and separated tokens.

### A non-optional catch fallback can obscure the expected type

Diagnostic gap on `d8169e482`. In a function taking `values [I32]` and returning `I32?`, `received I32? = values.get(0) catch then none` reports `MOTH-RULE-0053` asking for optional context despite the annotation. Substituting a local `missing I32? = none` for the fallback gives the useful `MOTH-TYPE-0001` with expected `I32` and found `I32?`. Both rejections are correct. With `values = [1]` at entry the literal already gets the type mismatch.

The second JSON trial also hit `MOTH-RULE-0053` in a return. On both `d8169e482` and `bf69a2a33`, wrap a helper returning `I32, Error!` in an `I32?` function. `return read(values) catch then none` reproduces it. Include this return path alongside the annotated binding.

Compare the known-type `NONE_LITERAL` path in `src/compiler_frontend/ast/expressions/parse_expression_literals.rs` with deferred catch checking. Explain that recovery needs the lookup's success type. Preserve `catch then none` for optional successes and `return values.get(0) catch { return none }` for the optional function.

### Recursive writer trips the call summary containment check

Confirmed on `d8169e482` and `9aa01f26e` with `moth check --terse`. The JSON toolkit's parser and writer each trigger `MOTH-INFRA-0001` with `typed call postconditions narrowed` independently. Stubbing both recursive paths makes the project check cleanly. This single file reproduces the writer failure without an entry call or a recursive type.

```moth
Node = (:
    Text = (value String),
    Mark,
    Object = (members [I32]),
)
Printer = (_out String = "", _depth I32 = 0)

write {
    this ~Printer, document [Node], id I32
:
    node = document.get(id) catch { return }
    if node {
        case Text |value as text|: ~this.write_text(copy text)
        case Mark: ~this.mark()
        case Object |members|: ~this.write_object(document, copy members)
    }
}

mark {
    this ~Printer
:
    ~this._depth += 1
}

write_object {
    this ~Printer, document [Node], members [I32]
:
    loop members |member, position| {
        if position > 0 { ~this._out.push(',') }
        ~this.write(document, member)
    }
}

write_text {
    this ~Printer, text String
:
    loop text |letter| {
        if letter is not 'a' { ~this._out.push(letter) }
    }
}

```

Each of three independent changes passes while keeping recursion. Inline `~this._depth += 1` at `case Mark`, change the increment in `mark` to `~this._depth = 1` or push the comma unconditionally. Removing just the recursive call in favour of a literal push also passes.

Trace successive candidates in `src/compiler_frontend/analysis/borrow_checker/metadata.rs` at `admission.transition`. The check in `public_call_summary.rs` detects a lost fact. Compare ports, retention, permissions and success and error paths in `typed/lane.rs::contains_transfer` to distinguish an unstable summary from a containment comparison error. Start with the checked helper's failure path and the conditional write before re-entry. Keep the invariant. Cover both recursive components and require a source diagnostic or successful check, never internal failure.

The second JSON trial reproduces the same failure on `d8169e482` and `bf69a2a33` with either parser or writer recursion alone. Stubbing both passes. This parser reduction fails on both with one recursive function, an explicit depth bound and no variant dispatch.

```moth
Cursor = (source String, position I32)
Document = (nodes [[I32]])

store {
    this ~Document, items [I32] -> I32, Error!
:
    ~this.nodes.push(items)
    return this.nodes.length() - 1
}

parse {
    cursor ~Cursor, doc ~Document, depth I32 -> I32, Error!
:
    items ~[I32] = []
    if depth <= 0 {
        return ~doc.store(items)!
    }
    loop {
        child = parse(~cursor, ~doc, depth - 1)!
        ~items.push(child)
        ch = cursor.source.get(cursor.position)!
        if ch is ',' {
            ~cursor.position += 1
            continue
        }
        break
    }
    return ~doc.store(items)!
}
```

Three independent changes pass while retaining recursion. Return `0` at the depth limit, push `copy items` in `store` or replace the checked subtraction with `return 0`. Pushing `0` instead of `child` still fails. Compare the retained input and error paths of `store` at the base case and after the loop. Check whether the first lost fact matches the writer's before assuming a common cause.

### A call argument takes the mutable marker from its receiver call

Confirmed on `d8169e482` and `9aa01f26e`. Given a mutable `store`, a method `add` taking `this ~Store` and returning `I32` and a shared parameter `x I32`, both `sink(~store.add())` and `sink(x = ~store.add())` report `MOTH-RULE-0047` suggesting the spelling already present. `sink((~store.add()))`, `[~store.add()]` and binding the result first all pass.

In `src/compiler_frontend/ast/expressions/call_arguments.rs`, argument routing consumes a leading `MUTABLE` before the expression sees it. Resolve the marker against the receiver call or the outer place argument exactly once. Test positional and named arguments, constructors and `push` alongside real mutable arguments such as `sink_mut(~store.field)`. Keep rejecting a missing receiver marker.

### A captured list appears to conflict with a fresh output

Reproduced on `d8169e482` and `9aa01f26e`. Suspected borrow precision issue. This reduction needs no callback, generic argument or use of the captured element.

```moth
Node = (: Null, List = (items [I32]))

lookup {
    nodes [Node] -> Node?
:
    return nodes.get(0) catch { return none }
}

read {
    nodes [Node] -> [I32]
:
    if lookup(nodes) is |node| {
        if node {
            case List |items|:
                result ~[I32] = []
                loop items |id| { ~result.push(1) }
                return result
            else: return []
        }
    }
    return []
}

```

`MOTH-BORROW-0003` at `~result.push(1)` names `items`. Pushing `id` also fails. Dropping `|id|`, iterating a local copy or binding `node = nodes.get(0) catch { return [] }` before the match each passes for the literal push. Compare the projected roots from the optional call result and loop element against the fresh allocation in `analysis/borrow_checker/transfer/access/conflicts.rs`. Keep conflicts for genuine aliases.

A second probe on `d8169e482` also depends on the optional lookup. Change the payload to `Text = (value String)` and match it inside a mutable printer method. With `case Text |value as text|: ~this.append(copy text)`, where `append` pushes characters into `this.out`, the receiver gets `MOTH-BORROW-0007`. Binding the copy first or using direct `get` with early return passes. Trace when the captured source stops being live relative to receiver activation. Verify whether the two symptoms share a cause before changing either check.

### A borrow diagnostic suggests reading through the same receiver

Reproduced on `d8169e482`. With `Printer = (_out String, _indent String)` and `append` appending the characters of its second argument to its first, `append(~this._out, this._indent)` in a mutable method gets `MOTH-BORROW-0003`. It says to read through `this` while already doing so. Inline `copy this._indent` still fails. Binding that copy before the call passes, as does the original call on a local record with two fresh strings.

Compare the field paths in the conflict check and preserve both access sites in `compiler_messages/render/borrow.rs` when both names collapse to one root. Check whether the two string fields can share storage before changing acceptance. The first argument captures a mutable projection before the second argument runs.

### A missing comma in a method export looks like runtime code

On `d8169e482`, place `T.first` and `T.last` on consecutive lines under one bare `$export` in a facade exporting `T` with both methods. The second line reports `MOTH-RULE-0023` for an invalid top-level runtime statement. Adding a comma after `T.first` passes. In `headers/file_parser.rs::parse_receiver_method_selections`, check for an immediately following method selection and suggest the comma. Keep unrelated top-level statements and trailing commas invalid.

### Deferred syntax can surface as an unrelated type or dependency error

Diagnostic gaps on `d8169e482`. Both features remain unsupported.

- `Value = (children [Value])` reports the recursive type restriction (`MOTH-RULE-0043`). Splitting it into `Value = (children [Member])` and `Member = (value Value)` hits generic cycle detection (`MOTH-RULE-0033`). Check whether Stage 3 can distinguish this nominal cycle from ordinary dependency cycles using existing edge facts.
- `reader, writer Channel of String = Channel()` and parameters typed `ChannelReader of String` or `ChannelWriter of String` give unknown type (`MOTH-RULE-0035`). Child dispatch gives `MOTH-DEFERRED-0001`. Check recognition of these specific type positions against the Channels plan before changing name resolution. Keep unrelated unknown names distinct.

### Collection length blocks numeric guarantees

Confirmed on `d8169e482` with `moth check --terse`. Both this body and `loop items { break }` followed by `return 1` fail with `MOTH-RULE-0091`. Replacing `NOT_FAIL` with `NOT_USE_FAST_MATH` gives the same result. Just `return 1` passes both.

```moth
size {
    must NOT_FAIL, items [I32] -> I32
:
    return items.length()
}
```

The diagnostic names `@core/collections.__moth_collection_length` as an unknown external. `collection_definition` in `src/builder_surface/core_packages/collections.rs` registers every operation with `ExternalNumericContract::Unknown`. Verify the builtin length contract on each backend and carry its proven guarantees into HIR constraint analysis for both direct and generated calls. Keep unknown hosts conservative. Report the source operation if a proof fails.

### A generic success type absorbs the error slot

Confirmed parsing ambiguity on `d8169e482`. This gets `MOTH-RULE-0057` reporting three arguments for `Pair`. Dropping `, Error!` passes. So does declaring `NamedCount as Pair of String, I32` and returning `-> NamedCount, Error!`.

```moth
First = {}
Second = {}
Pair of First, Second = (left First, right Second)

make {
    -> Pair of String, I32, Error!
:
    return Pair("abc", 1)
}
```

In `src/compiler_frontend/declaration_syntax/type_syntax/parse.rs`, `comma_separates_signature_member` keeps consuming arguments in return position. Settle the boundary for multiple successes and a final error before changing parsing. A generic error type can itself end in `!`, so splitting before every last argument would break valid applications. If an alias is required, document it and suggest it at the comma. Cover both readings and genuine arity errors.

### Terse errors display a slash in place of a pipe

On `d8169e482`, give `found I32? = 1` to `if found is |_| { io.line("present") }`. Plain `moth check` expects a name inside `|...|` (`MOTH-RULE-0049`). `--terse` prints `/.../`. In a function returning `Bool`, `return found is |_|` reports an unexpected `/` instead of `|` (`MOTH-SYNTAX-0002`).

`sanitize_terse_field` in `src/compiler_frontend/compiler_messages/render/terse.rs` replaces every delimiter with a slash. Preserve the five fields and describe the token as a pipe where literal spelling cannot survive. Compare both renderers with actual division and binding syntax. The loop remedies in AUD-0248 covered different messages.

### Literal loop steps count as an escaping failure

Precision issue on `d8169e482`. In `@mod.moth`, both this export and a version with `items [I32]` and `loop items by -1 { break }` get `MOTH-RULE-0051`. Both pass with the step omitted. No ordinal or checked body operation is involved.

```moth
$export
walk {
    limit I32
:
    loop 0 to limit by 1 { break }
}
```

`RangeLoopSpec::has_zero_step_guard` tests only for an explicit step. The authored collection path in `hir/hir_statement/loop_lowering.rs` also emits the guard. Review whether known non-zero integer steps should eliminate this failure in both lowering and constraint evidence. Existing template and fast-math tests observe authored guards, including `implicit_failure_private_template_loop_rejected`. Preserve literal zero rejection, dynamic zero failure even on empty input, floating no-progress and ordinal overflow checks.

### Checking pushes to distinct receiver fields slows sharply

Reduced from the KV store. Save this as `fields.moth` and run a debug `moth check fields.moth --terse`. No entry call, map, codec or template is needed.

```moth
Store = (
    f0 [String], f1 [String], f2 [String], f3 [String], f4 [String], f5 [String],
)

put {
    this ~Store, key String
:
    ~this.f0.push(key)
    ~this.f1.push(key)
    ~this.f2.push(key)
    ~this.f3.push(key)
    ~this.f4.push(key)
    ~this.f5.push(key)
}

restore {
    this ~Store, keys [String]
:
    loop keys |key| { ~this.put(key) }
}
```

On `d8169e482`, four, five and six fields with matching pushes took about 0.2 s, 1.3 s and 13.8 s respectively. Keeping all six fields but pushing six times to `f0` passed in 0.04 s. Taking one `key String` in `restore` and calling `~this.put(key)` once still took 1.9 s with six fields. The loop amplifies growth already present in straight-line code. A local A2 snapshot over `24d28dce5` also exceeded six seconds with the loop.

Profile the direct call first. Count distinct permission and alias states per field in call summary construction and borrow replay, then compare the loop join. Check for overlap with [nested construction growth](#runtime-borrow-validation-slows-sharply-with-nested-ordered-constructions) before merging investigations. The responsible stage and the contribution to the full project's timeout remain unconfirmed.

### A character lookup can block writes to a fresh buffer

Suspected borrow precision issue from Routekit. Confirmed on `d8169e482` and `bf69a2a33` with `moth check --terse`. The inner push reports `MOTH-BORROW-0007` on `buffer`. No receiver method, variant or captured option is needed.

```moth
nonempty {
    text String -> [String]
:
    if text is "" { return [] }
    return [text]
}

collect {
    text String -> [String], Error!
:
    parts = nonempty(text)
    result ~[String] = []
    loop parts |part| {
        if part.get(0)! is ':' {
            buffer ~String = ""
            loop part |ch| { ~buffer.push(ch) }
            ~result.push(buffer)
        }
    }
    return result
}
```

Binding `initial = part.get(0)!` before the test names `initial` as the conflicting alias. Pushing `copy ch` still fails. Pushing a literal, looping over a local copy of `part` or removing the empty return in `nonempty` each passes independently. Extracting the character loop into a helper also passes in Routekit.

Compare the two return paths, element origins and liveness of the condition's lookup at the inner push in `analysis/borrow_checker/transfer/access`. Check for overlap with the [captured list report](#a-captured-list-appears-to-conflict-with-a-fresh-output). Keep rejecting mutations of a source with a live element borrow.

### Missing variant separators can suggest renaming the variant

On `d8169e482` and `bf69a2a33`, `Segment = (Literal = (text String), Wildcard = (name String))` reports `MOTH-RULE-0021` asking for snake case. Without a colon these are indeed fields. Adding `:` after the opening parenthesis passes. Consider a conditional hint about the separator when a PascalCase field resembles a payload variant. Use the existing declaration context in `declaration_syntax/custom_type.rs` and the naming diagnostic in `compiler_messages/render/declarations.rs`. Preserve the field interpretation and ordinary casing diagnostics.
