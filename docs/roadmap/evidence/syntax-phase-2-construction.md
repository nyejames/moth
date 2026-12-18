# Syntax Phase 2: current literal and template construction

Baseline: accepted Phase 1 `4d95c9090c58dfbda1654fc7d0ae3064ff3417b6` on `feature/wiring-official-handoff`. This checkpoint changes private implementation and strengthens existing assertions under Alpha grammar. It is not a canonical integration gate or a syntax/target support change.

## Owners and retained boundaries

| Boundary | Phase 2 decision |
|---|---|
| Curly collection and map literals | `parse_expression_dispatch.rs` dispatches the opener; `builtins/expression_parsing.rs` resolves collection or map geometry into the receiving context types defined in `type_coercion/parse_context.rs`. Declarations supply the capacity-only shorthand receiver directly. Inference parses the first operand, selects a shape from the delimiter, then settles the operand under that role. Explicit and inferred paths share one result finisher per shape after checking the closer. `LiteralSide`, entry records and typed builders remain the owners. Fixed capacity and empty shorthand are checked before deferring; exact optional wrapping and pending numeric completion retain their receiver. Ready map keys are checked during entry completion; deferred keys are checked after exact materialisation in the original order. HIR consumes completed operand ranges, collection items in order and map key before value. No new parser, TIR path or HIR operation. |
| Template slots | Construction classifies live heads in `template_head_parser`, composes them in `head_chain`, then attaches occurrence-based overlays to the final root. `slot_layout` owns exact schema and occurrence facts; `contribution_shape` classifies child wrapper and control-flow shape; `contributions` groups loose chunks and routes them. Routing and ordered-key enumeration now borrow the same sorted positional set without a temporary vector. Routing skips formatting whitespace before advancing and falls through to default only after positions are exhausted; ordered enumeration still visits default, numeric positions, then named slots by spelling. `schema` fills defaults and resolves supplied presence. `slot_plan` and runtime handoff preserve per-occurrence defaults/wrappers, single source evaluation with replay, and independent nested plan boundaries. |

The effective-view root, phase and overlays still govern preparation. ConstRequired admits no runtime dependency in inactive authored bodies or presence-only payloads; Value uses its own preparation and can preserve a runtime outcome. No results are reused across modes or views. Phase 3 owns the head/body partition and comparison-copy work and publication/operand/handoff verification. Phase 4 owns Alpha curly/shorthand and implicit receiver-chain deletion, unified brackets and transparent `String`/`[Char]`.

## No-loss ledger delta

| Original case | Purpose and owning stage | Result and target | Replacement and replay |
|---|---|---|---|
| `tests/cases/aggregate_late_u64_map_keys_runtime` | Stage 4 retained map construction, Stage 5 authored operand order, executed HTML output | Exact U64 max and max−1 keys stay distinct with payloads `9` and `7`; max−2 stays absent. A separate map with a pending raw first entry observes key/value effects `1234` and three entries. HTML succeeds without warnings. | Same case and target. Original lookup assertions retained, order assertion added. Both compilers pass the stronger case. |

No fixture, authored family or backend block retired. `moth tests --list` matched byte for byte (3,576 cases), and `moth tests --audit` recorded 4,161 backend expectations. The existing routing unit now uses keys declared `3, 1` and asserts chunks fill `1, 3`; separate units still cover default fallback and rejection on excess meaningful content. This changes no registry entry.

## Matched output, rejections and cost

Darwin arm64, Rust 1.99.0, Node 24.21.0. `cargo build --locked --quiet -p moth-cli --bin moth` and `cargo build --locked --quiet -p moth --bin data_layout_memory_probe --features detailed_timers,data_layout_memory_probe` produced saved before/after executables. `RAYON_NUM_THREADS=4 data_layout_memory_probe <input>` took a warmup and three serial samples of the same source paths per version. The five `moth build . --release` artifact pairs matched byte for byte, including whitespace. Local raw data, binaries and replay scripts remain in `tmp/syntax-phase2-4d95c909/`.

| Input | Identical HTML bytes | Successful allocator calls, before → after | Peak / live-report bytes, both |
|---|---:|---:|---:|
| Flat collection + typed U64 map, no template | 17,366 | 12,331 → 12,331 | 414,112 / 32,255 |
| `collection-stress.moth` | 119,607 | 185,509 → 185,509 | 9,217,323 / 32,249 |
| Positional slot fixture | 11,816 | 11,122 → 11,120 | 370,783 / 32,132 |
| `template-stress.moth` | 14,248 | 31,258 → 31,256 | 883,563 / 32,363 |
| Repeated runtime slot from the activation baseline | 14,073 | 13,344 → 13,344 | 450,895 / 32,251 |

The positional and stress reductions are two allocator calls per measured fixture, not per key; they do not imply lower peak bytes or faster execution. The flat input has no template construct and records zero TIR preparation attempts/visits, slot schema walks or runtime slot handoffs. The repeated-slot control retains one runtime slot handoff. The initial collection batches differed primarily in borrow convergence rather than AST assembly. Six final interleaved pairs (alternating version order after warmup) gave total medians 236.463 → 236.826 ms and AST medians 14.406 → 14.302 ms; median paired differences were +1.457 ms total and −0.130 ms AST. No repeatable regression or latency improvement established. These allocator byte deltas are not RSS.

`moth check <case>/input/@entry.moth --terse` matched six byte-identical exit-1 results (one error, no warnings): exact-key duplicates `MOTH-SYNTAX-0033` at `8:47` (late receiver) and `1:46` (typed), fixed capacity overflow and shorthand ambiguity `MOTH-SYNTAX-0016` at the opening braces `2:21` and `2:17`, unknown `$in` `MOTH-RULE-0052` at `5:21`, and inactive const `if` body `MOTH-SYNTAX-0022` at `5:2`. The slot fixture also asserts the reason and site on both HTML targets. These receipts verify primary starts, not full span ends or all related labels.

## Focused checks

- `just fmt-check`; `cargo clippy --locked -p moth --lib`.
- `cargo test --locked --quiet -p moth --lib <filter> -- --format terse`: `collections_tests`, `slot_composition_tests`, `slot_layout_tests`, `create_template_node`, `normalize_ast_slot_tests`, `expression_dispatch_tests`, `preparation_tests`, `slot_application_tests` (516 passes).
- `moth tests --case <id> --terse`: 23 distinct cases, 27 backend expectations passed on each revision. The four mandated cases are `aggregate_late_u64_map_keys_runtime`, `template_head_insert_before_head_receiver`, `template_slot_defaults_multiple_named_inserts` and `template_supplied_presence_only_laziness`. Additional controls cover exact keys, optional and Float16 receivers, capacity, positional whitespace, repeated slot evaluation and inactive const branches.
- Codec parity: `cargo test --locked --quiet -p moth --lib mon_syntax_parity -- --format terse` (33 passes) and `cargo test --locked --quiet -p moth-mon -- --format terse` (108 tests and 1 doctest passed).
- `just test-honesty-audit`: zero hard findings and zero integrity findings.
- `moth check docs --terse` clean; `moth build docs --release` built 95 files. Observed rebuilt cheatsheet and progress pages retain the accepted transparent alias versus current separate Alpha `String`. Highlighted final-syntax listings do not compile as Alpha examples.
- No routine/full merge gate, feature matrix, scaling or cross-host qualification. No pruning or ref publication.

## Independent Slice review

The reviewer accepted the executable slice, checked all eight audit outcomes and independently compared the five artifacts, exact failure receipts and measured costs. The late duplicate still reaches `invalid_map_literal.duplicate_known_key` at its second key; the latest HTML order witness detects either entry reversal (`3412`) or value-before-key evaluation (`2143`). The review corrected ownership descriptions for receiving-context resolution and contribution grouping above. No executable correction or new support claim resulted.
