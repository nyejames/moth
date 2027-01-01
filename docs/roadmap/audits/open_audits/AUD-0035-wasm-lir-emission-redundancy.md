# AUD-0035: Wasm LIR and emission redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `backends.wasm.lir_emission` - Wasm LIR data model, module emission and runtime support (`src/backends/wasm/{lir,emit,runtime}/**` and top-level `src/backends/wasm/*.rs`), excluding `hir_to_lir/**`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. The HTML mixed JavaScript/Wasm plan is queued and already names several old owners in this area for deletion (see below), so findings avoid re-filing those plan-owned removals. Ported numerical algorithm bodies were not line-audited (see Limitations).

## What was inspected

Read in full:

- `src/backends/wasm/mod.rs`, `backend.rs`, `request.rs`, `result.rs`, `debug.rs`, `support.rs`
- `src/backends/wasm/lir/{mod,module,function,types,linkage,instructions,debug_dump}.rs`
- `src/backends/wasm/runtime/{mod,strings,memory,imports}.rs`
- `src/backends/wasm/emit/{mod,module,sections,functions,instructions,exports,imports,data,types,validate,names,helpers,vec_helpers,checked_float,checked_integer}.rs`

Read partially (headers, item lists, local-layout tables, comments and the sections cited below):

- `src/backends/wasm/emit/float_format.rs`: lines 1-305 (tables, helpers, local layout, `emit_float_to_decimal`), 1490-1600 (`emit_f64_to_half_bits`), 1694-1706, 1892-2235 (`emit_string_from_float`, `emit_write_digits_reverse`). Ryu f32/f64, rounding, half-decimal and fixed/scientific renderer bodies were not line-read.
- `src/backends/wasm/emit/float_power.rs`: lines 1-80 and its comment lines. Polynomial body not line-read.
- `src/backends/wasm/emit/float_remainder.rs`: lines 1-50 and its comment lines.
- `src/backends/wasm/emit/binary16.rs`: lines 1-60 and item list.

Producer and consumer context read but not audited:

- `src/backends/wasm/hir_to_lir/{function,expr,context,ownership}.rs` (comparison, signature, block-id and `DropIfOwned` producers only)
- `src/projects/html_project/wasm/{request,artifacts}.rs` (request construction and debug-output consumption)
- `src/compiler_frontend/ast/expressions/eval_expression/operator_policy/comparison.rs` (which types reach ordered and equality comparisons)
- Caller evidence searches across `src/`, `crates/`, `xtask/` and `tests/`, including `src/backends/wasm/tests/**` and `src/projects/html_project/**/tests`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Target-contract validation`, `Backend-facing compiler handoff` and `Numeric scalar storage and carriers`
- `docs/roadmap/plans/html_project_backend_wasm_final_implementation_plan.md`: `Status`, Phases 6-12 and `Old owners and paths to remove`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `analysis.numeric_proofs` (AUD-0022..0025) explicitly excludes Wasm LIR emission. `backends.feature_validation` (AUD-0020) covers only `backend_feature_validation.rs`.
- `docs/roadmap/completed_audits_log.md` and `closed_audits/`: no earlier report covers this area.
- `docs/bug-reports.md`: no Wasm entry.
- `docs/roadmap/open-audit-findings.md`: AUD-0033 covers `hir_to_lir/**` (producer side), not this area.
- The HTML mixed JavaScript/Wasm plan (status `queued`) already owns these removals, so they are **not** filed here: `WasmCfgLoweringStrategy::DispatcherLoop` and dispatcher-loop emission, the flat `WasmLirBlock`/`Jump`/`Branch` model, `WasmFunctionEmissionPolicy::AllFunctions`, `moth_start`, the helper-export boolean structs and their duplicated name tables, `StringFromI64` bridge consolidation, per-module memory section emission and the empty `name` custom-section placeholder (Slice 11B). F04 and F06 overlap plan phases and say so.

## Findings

### AUD-0035-F01: Backend debug flags and outputs have no production producer and no reader

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the HTML request builder uses `..WasmBackendRequest::default()`, the eight flags are set only by two test fixtures, and no code reads the four emit-level texts or `lir_text`/`runtime_layout_text`; the queued Wasm plan does not own this plumbing.

#### Evidence

- `src/backends/wasm/request.rs:140-157` declares eight `WasmDebugFlags`. The only production request builder, `src/projects/html_project/wasm/request.rs:32-51`, uses `..WasmBackendRequest::default()`, so every flag is `false` in production.
- `show_wasm_plan`, `show_lir` and `show_wasm_runtime_layout` have no setter anywhere in `src/`, `crates/`, `xtask/` or tests. `show_wasm_exports` is set only at `src/backends/wasm/tests/lowering/lowering_tests.rs:1842-1845`, and the test never reads the resulting text. The section, index, data-layout and validation flags are set only by the test fixture at `src/backends/wasm/tests/emit/emit_tests.rs:2617-2623`.
- `src/backends/wasm/debug.rs:12-97` builds `plan_text`, `lir_text`, `exports_text` and `runtime_layout_text`. `src/backends/wasm/lir/debug_dump.rs` is reachable only through `show_lir` (`debug.rs:23-25`).
- `src/backends/wasm/backend.rs:83-95` copies four emit texts into `WasmDebugOutputs` (`result.rs:20-38`). No code or test reads `wasm_sections_text`, `wasm_indices_text`, `wasm_data_layout_text`, `wasm_validation_text`, `lir_text` or `runtime_layout_text`.
- The one consumer, `src/projects/html_project/wasm/artifacts.rs:180-185, 284-340`, reads `plan_text` and `exports_text`, which are always `None` under the production request.
- Independently of the flags, `src/backends/wasm/emit/module.rs:136-146` always builds the section, index and data-layout strings and sorts all LIR functions for them. Only `emit_tests.rs:2520` reads one of these (`data_layout_text`), and it reads it directly from `emit_lir_to_wasm_module`, not through the backend flags.

#### Counter-explanation tested

The flags may be a developer debugging hook toggled locally. But no compiler-wide debug switch, CLI flag or constant reaches them, unlike the HTML builder's `SHOW_HTML_WASM_*` constants. Turning one on means editing the request builder, and even then four of the outputs have no reader. Debug text is useful in principle. These particular paths are unreachable, not merely quiet.

#### Violated contract or cost

AGENTS.md: "Avoid speculative extension points, unused configuration and scaffolding for future work." The plumbing spans about 250 lines across `request.rs`, `result.rs`, `debug.rs`, `lir/debug_dump.rs`, `backend.rs` and the HTML consumer. Every new emit or LIR field invites a matching debug field nobody sees. The emit-level strings are built on every emission (see Limitations: no speedup is claimed).

#### Root owner

`src/backends/wasm/request.rs` (`WasmDebugFlags`) and `src/backends/wasm/result.rs` (`WasmDebugOutputs`), with `debug.rs`, `lir/debug_dump.rs` and the copy block in `backend.rs`.

#### Suggested correction

Non-authorising. Either delete `WasmDebugFlags`, `WasmDebugOutputs`, `debug.rs`, `lir/debug_dump.rs` and the copy block, and let the HTML builder drop its always-`None` inputs, or wire one real compiler debug switch and delete the outputs it doesn't use. Keep the emit-level data-layout text only if the test that reads it remains the owner of that contract. Otherwise build it only on request.

#### Fix scope and preserved invariants

Emitted bytes, exports and LIR are unchanged. HTML debug printing via `SHOW_HTML_WASM_*` keeps its own summaries.

#### Required validation

Targeted `cargo test` for `backends::wasm` and `projects::html_project::wasm`, plus a repo-wide search for the removed field names.

#### Linked findings

AUD-0035-F02 (same request object), AUD-0036-F01 (comments describing this plumbing).

#### Resolution 2026-12-03

Removed unused backend debug flags, generated text and result storage. The existing LIR and artifact bytes, optional name section, validator and HTML plan/export text remain supported. The alignment test checks the original two static data entries directly, and a validated byte test checks the name section in both modes. All 73 Wasm backend tests, six HTML-Wasm project tests, five exact CLI cases and three byte-identical release builds passed.

### AUD-0035-F02: `WasmTargetFeatures` carries five flags with no supported true value

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - no producer sets any `WasmTargetFeatures` field, three are rejected when true and two are read only by the debug dump; plan Phase 11A explicitly rejects a second backend feature registry.

#### Evidence

- `src/backends/wasm/request.rs:97-114` declares `use_wasm_gc`, `enable_runtime_ownership`, `enable_bulk_memory`, `enable_multi_value` and `enable_reference_types`.
- Production never sets any of them (`html_project/wasm/request.rs:50` uses the default).
- `backend.rs:181-206` rejects `use_wasm_gc`, `enable_multi_value` and `enable_reference_types` when true. The comment at `backend.rs:202-203` states that `enable_bulk_memory` has no effect.
- `enable_runtime_ownership` and `enable_bulk_memory` are read only by the unreachable plan dump at `debug.rs:50-58`.
- The only test uses are one rejection test (`emit_tests.rs:2398, 2448`) and one default assertion (`lowering_tests.rs:563`).

#### Counter-explanation tested

The flags could reserve a target-capability seam for later Wasm features. The queued plan (Phase 11A) says to map validation features "to the compiler-approved target capability profile" using "existing builder target facts, not a second backend feature registry". That rules out this struct as the future seam. Rejecting impossible requests protects nothing, because no caller can request them.

#### Violated contract or cost

AGENTS.md forbids speculative extension points and unused configuration. Three validation branches and their messages, a rejection test and two inert fields are kept up to date for states no caller can reach.

#### Root owner

`src/backends/wasm/request.rs` (`WasmTargetFeatures`) and `backend.rs::validate_feature_flags`.

#### Suggested correction

Non-authorising. Delete `WasmTargetFeatures`, `validate_feature_flags`, the plan-dump line and the rejection test. Move the bulk-memory assumption into the emitter's module documentation, where helper `memory.copy` use lives.

#### Fix scope and preserved invariants

Emitted bytes are unchanged. Target capability validation stays with `backend_feature_validation.rs` and the plan's future builder target facts.

#### Required validation

Targeted `backends::wasm` tests, plus a search for the removed field names.

#### Linked findings

AUD-0035-F01.

#### Partial resolution 2026-12-03

The debug cleanup removed the unread ownership and bulk-memory flags.
The remaining three target flags still serve explicit rejection paths.

### AUD-0035-F03: Runtime string helpers duplicate append, decimal-digit and header-layout emission

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the append bodies at `helpers.rs:212-325` and `:327-445` differ only in the handle load and local constants, and the layout offsets are restated as described; added that plan Phase 6 ("Generate runtime helper functions through structured Wasm LIR") will rewrite these helper bodies, so the consolidation should be sequenced with or folded into that phase, while the single-owner layout offsets remain a valid requirement.

#### Evidence

- **Append body.** `src/backends/wasm/emit/helpers.rs:212-325` (`StringPushLiteral`) and `:327-445` (`StringPushHandle`) emit the same sequence: `new_len` computation, length-wrap trap, capacity check, doubling-overflow trap, `rt_alloc`, `memory.copy` of old content, header updates, tail-wrap trap, append `memory.copy` and length store. About 95 lines match, including identical overflow comments. The only differences are that `StringPushHandle` first loads `src_ptr`/`src_len` from the handle (`:338-345`) and shifts its local indices by one.
- **Decimal digits.** `StringFromI64` (`helpers.rs:569-688`, inline in the match) and `emit_string_from_u64` (`:722-815`) repeat the `StringNewBuffer`/`StringFinish` index lookups (`:572-589` vs `:726-743`), the 20-byte region setup and the same do-while `rem_u`/`div_u` digit loop (`:629-657` vs `:768-796`). Only the sign prelude and suffix arithmetic differ.
- **Header layout.** The buffer and finalized-string layouts are documented once (`runtime/strings.rs:3-10`), then encoded as raw offsets in `helpers.rs` (`memarg(0/4/8)` throughout), in the hand-written header stores of `StringFromI64`/`U64` (`:672-683`, `:804-810`), and again in `float_format.rs:2120-2130`. There `emit_string_from_float` allocates and writes the 8-byte finalized `{ptr, len}` handle itself instead of using `StringFinish`.

#### Counter-explanation tested

Generated-Wasm helpers are often written out longhand for readability, and per-helper local layouts differ. But the duplicated blocks are behaviourally identical once their locals are named, so an emitter function taking local indices would cover both. A Wasm-level call from `StringPushHandle` into `StringPushLiteral` after loading `{ptr, len}` would also work. The overflow guards were evidently added twice already. `StringFromFloat`'s direct layout write could be deliberate to avoid a buffer header. If so, the finalized-handle layout still needs one owner (a named offset constant or a shared `emit_finalized_string` routine) so a layout change cannot miss the float path.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule." A future change to the growth policy, a wrap guard or the handle layout must be repeated in two to four places. A missed copy produces a silent memory-safety divergence in generated code, not a compile error.

#### Root owner

`src/backends/wasm/emit/helpers.rs` (string helper emission), with the layout fact owned by `runtime/strings.rs`.

#### Suggested correction

Non-authorising. Extract one append emitter parameterised by source locals (or make `StringPushHandle` call `StringPushLiteral`). Extract one decimal-digit loop and one helper-index lookup. Name the buffer and finalized-handle field offsets once beside `WasmRuntimeHelper` and use them in `helpers.rs`, `float_format.rs` and the integer formatters.

#### Fix scope and preserved invariants

Each helper's trap conditions, trap order, growth policy, signed `i64::MIN` handling and exact output bytes stay the same. The plan's later string-model redesign (Phase 7) may supersede the layout but not the duplication rule.

#### Required validation

Existing string concatenation, numeric formatting and float-formatting emit tests, with `validate_emitted_module` enabled. Optionally compare helper bodies byte for byte before and after.

#### Linked findings

AUD-0035-F07 (helper-index lookup duplication).

### AUD-0035-F04: Emission reconstructs each function's entry block that HIR already owns

- State: `rejected`
- Kind: `Redundancy`
- Verification: rejected (2026-12, independent verifier) - `determine_entry_block` is called only from `emit_lir_function`'s dispatcher-loop prologue (`emit/functions.rs:62-75`) over the flat `WasmLirBlock` model, and both "dispatcher-loop emission code" and the "`WasmLirBlock` flat block model" are listed under `Old owners and paths to remove` in the queued Wasm plan (Phase 6/10), which this report's own baseline says it does not re-file. Adding a LIR entry field now would be throwaway work, because a structured body-tree LIR has no entry-block id. The possible wrong-entry fallback for a loop-header entry block is a correctness lead for `docs/bug-reports.md`, not a Redundancy finding.
- Correctness follow-up: the current HIR builder creates the function entry before allocating its body blocks. Loop back edges lead to separate headers. Both normal and selected-block lowering include the entry and assign LIR IDs in sorted HIR order. Export adapters have one block. A normal HTML-Wasm build and Node execution of a function starting with a loop produced the expected `count=1`. The wrong-entry lead is retired for the current producers. Phase 6 still owns replacing the flat dispatcher.

#### Evidence

- `HirFunction::entry` is the authoritative entry block (used at `src/backends/wasm/hir_to_lir/function.rs:229`). `WasmLirFunction` (`src/backends/wasm/lir/function.rs:8-21`) carries no entry, and LIR block ids follow sorted HIR block order or the build-selected block order (`hir_to_lir/function.rs:52-56`, `context.rs:160-163`).
- `src/backends/wasm/emit/functions.rs:200-256` (`determine_entry_block`) rebuilds the entry by counting predecessors over every terminator. It falls back to the smallest block id when no zero-in-degree block exists (`:244-250`) and reports an infrastructure failure when several exist (`:252-255`).

#### Counter-explanation tested

The producer may always place the entry first, which would make the heuristic harmless. But nothing in the LIR contract states that, and the emitter does not trust it either: it recomputes. The `roots.is_empty()` fallback exists because an entry block can be a loop target, which is exactly the case where in-degree cannot identify it. The queued plan (Phase 6) replaces the flat block model, which would also remove this function. Until then the reconstruction is a second, weaker owner of an HIR fact.

#### Violated contract or cost

AGENTS.md: "Later stages consume owned facts rather than ... reconstructing meaning from an earlier IR". Redundancy checklist: "Does a consumer ... infer a fact that its producer already owns?" The emitter does an extra full terminator pass per function, and its fallback can pick a non-entry block (see the incidental lead in the coordinator message).

#### Root owner

LIR function model (`lir/function.rs`) and `emit/functions.rs`. The producer side is in `hir_to_lir/function.rs` (AUD-0033's area).

#### Suggested correction

Non-authorising. Carry the lowered entry `WasmLirBlockId` on `WasmLirFunction` (or guarantee and validate "entry is block 0"), and delete `determine_entry_block`. If Phase 6 lands first, make sure the structured LIR keeps an explicit entry.

#### Fix scope and preserved invariants

Dispatcher behaviour for valid CFGs and deterministic block indices stay the same.

#### Required validation

Wasm emit and lowering tests covering loops whose header is the function's first block, plus selected-block HTML-Wasm cases.

#### Linked findings

AUD-0033 (producer side, `hir_to_lir`).

### AUD-0035-F05: Reserved LIR variants and local roles have no producer

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `RetainHandle`, `ConstStaticPtr`, `ConstLength`, `WasmLocalRole::StaticPtr` and `Length` have no production producer (only a hand-built emit test constructs the two `Const*` variants). The memory implementation plan removes `RetainHandle` with its first plan-driven Wasm slice. No plan or doc names the others.

#### Evidence

- `WasmLirStmt::RetainHandle` (`src/backends/wasm/lir/instructions.rs:340-344`) has no producer and no test. Its emitter arm emits nothing (`emit/instructions.rs:196-198`).
- `WasmLirStmt::ConstStaticPtr` and `ConstLength` (`lir/instructions.rs:270-279`) have no producer in `hir_to_lir`. They are constructed only by tests, and their emitter arms (`emit/instructions.rs:54-73`) carry their own error paths.
- `WasmLocalRole::StaticPtr` and `Length` (`lir/types.rs:63-68`) are constructed nowhere. Their own `allow(dead_code)` comments say so.
- Every item is kept alive with `#[allow(dead_code)]` and a "Reserved for ..." note that names no plan or owner.

#### Counter-explanation tested

Static-pointer materialisation could be needed when aggregate or string lowering lands. The queued plan does not name these variants, and `StringPushLiteral` already resolves static pointers and lengths from `plan.data_offsets`/`data_lengths` without them. Retain semantics would come from `ValidatedMemoryPlan` count transitions, which do not exist yet and would need their own contract, not a no-op placeholder. `LoadScalar`/`StoreScalar` were considered and deliberately excluded (see Checked and clean).

#### Violated contract or cost

AGENTS.md: "Avoid speculative extension points ... and scaffolding for future work"; style guide: "Avoid leaving unused variables and dead code ... Any lint suppression must be justified." Each variant adds an emitter arm, a debug-dump shape and match arms that every LIR consumer must handle.

#### Root owner

`src/backends/wasm/lir/instructions.rs` and `lir/types.rs`.

#### Suggested correction

Non-authorising. Delete `RetainHandle`, `ConstStaticPtr`, `ConstLength`, `WasmLocalRole::StaticPtr` and `WasmLocalRole::Length`, their emitter arms and the tests that construct them only to exercise those arms.

#### Fix scope and preserved invariants

Emitted output for current programs is unchanged.

#### Required validation

`cargo check` with dead-code warnings, and targeted `backends::wasm` tests.

#### Linked findings

AUD-0036-F02 (dead-code justification comments).

### AUD-0035-F06: `WasmMemoryPlan` and `HeapBaseStrategy` are constant configuration

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - every `WasmMemoryPlan` in `src` is `Default`, `max_pages` is always `None` so the `sections.rs:153-160` check cannot fire, and `heap_base_strategy` is read only by the two debug dumps.

#### Evidence

- `src/backends/wasm/runtime/memory.rs:92-119` defines a single-variant `HeapBaseStrategy` and a `WasmMemoryPlan` whose `Default` is the only value ever built. `hir_to_lir/context.rs:75` starts from `WasmLirModule::default()`, nothing assigns `memory_plan`, and tests also use `WasmMemoryPlan::default()` (`emit_tests.rs:2380, 2873`).
- `heap_base_strategy` is read only by the two debug dumps (`debug.rs:92`, `lir/debug_dump.rs:24`). `max_pages` is always `None`, so the "tables exceed the configured maximum memory" failure at `emit/sections.rs:153-160` cannot fire, and `MemoryType::maximum` is always `None` (`emit/module.rs:74`). `static_data_base` is always 0.

#### Counter-explanation tested

A memory plan seam might later receive builder-provided limits. But the compiler-owned physical authority is `ValidatedMemoryPlan`, and the queued plan (Phase 9/10) deletes per-module memory section emission. A future limit should come from that authority, not from a backend-local struct with no producer.

#### Violated contract or cost

AGENTS.md: avoid "unused configuration". It also blurs ownership with `ValidatedMemoryPlan`: a reader sees a "memory plan" on LIR that nobody plans.

#### Root owner

`src/backends/wasm/runtime/memory.rs`.

#### Suggested correction

Non-authorising. Replace `WasmMemoryPlan` with named emitter constants (initial pages, data base), delete `HeapBaseStrategy` and the unreachable max-page branch, or fold this into the plan's Phase 9/10 deletion.

#### Fix scope and preserved invariants

Memory section bytes, data offsets and heap base are unchanged.

#### Required validation

Emit tests for data layout and heap base.

#### Linked findings

AUD-0035-F01 (debug dumps are the only readers of `heap_base_strategy`).

### AUD-0035-F07: Helper function-index resolution is implemented four ways

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `exports.rs:100-110` and `instructions.rs:1654-1666` are identical, `checked_float.rs:10` already imports the `pub(super)` copy, and the inline lookups in `helpers.rs` and `float_format.rs` carry their own messages.

#### Evidence

- `src/backends/wasm/emit/exports.rs:100-110` (`helper_index`) is the same function, with the same error text, as `emit/instructions.rs:1654-1666` (`pub(super) helper_index`).
- The same lookup is also written inline in `emit/helpers.rs:38-44` (Alloc), `:572-589` and `:726-743` (StringNewBuffer/StringFinish, twice) and `emit/float_format.rs:1913-1922` (FloatToDecimal), each with its own message wording.

#### Counter-explanation tested

The duplicate in `exports.rs` could exist because the `instructions.rs` copy is `pub(super)`. But both files are children of `emit`, so `pub(super)` already reaches `exports.rs`, as `checked_float.rs:9-10` shows by importing it. The inline variants add no context the shared function lacks.

#### Violated contract or cost

AGENTS.md: "Look before you write. Don't re-implement what's a few files over." The failure messages drift, and a future change to helper index planning has six edit sites.

#### Root owner

`src/backends/wasm/emit/instructions.rs::helper_index`, or `sections.rs`, which owns `helper_indices`.

#### Suggested correction

Non-authorising. Keep one `helper_index(plan, helper)` (preferably as a `WasmEmitPlan` method beside `helper_indices`) and use it in all six places.

#### Fix scope and preserved invariants

No output change.

#### Required validation

`cargo check`, plus targeted emit tests.

#### Linked findings

AUD-0035-F03.

### AUD-0035-F08: The LIR `Copy`/`Move` distinction has no consumer

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `Copy` and `Move` share one emitter arm (`emit/instructions.rs:74-79`), no other LIR consumer distinguishes them, and the only producer is the `prefer_move` hint from AUD-0033-F07; the LIR variant has a separate owner, so the cross-linked fix is appropriate.

#### Evidence

- `src/backends/wasm/lir/instructions.rs:280-288` defines separate `Copy` and `Move` statements. The doc comment says "Explicit copy/move separation keeps ownership-optimization intent visible".
- The only emitter consumer merges them into one arm with identical `local.get`/`local.set` output (`src/backends/wasm/emit/instructions.rs:74-79`). Its comment admits that ownership-specific semantics are not implemented.
- `emit/sections.rs::runtime_helper_requirements` and every other emit pass ignore the difference. The only remaining distinction is the unreachable LIR debug dump (AUD-0035-F01).
- The single producer is `hir_to_lir/stmt.rs:1054-1064`, driven by the `prefer_move` hint that AUD-0033-F07 shows has no other consumer. The only other `Move` construction is a hand-built emit test (`emit_tests.rs:2722`).

#### Counter-explanation tested

The split could carry ownership intent to a later release or drop optimisation. But ownership transitions belong to `ValidatedMemoryPlan` (compiler-design-overview `Backend-facing compiler handoff`: the plan is "the sole authority for ... concrete ownership/count transitions"). A backend-local hint derived from `HirExpressionKind::Load` would be a second, unvalidated owner of that fact, not a seam for it.

#### Violated contract or cost

AGENTS.md: "Keep one owner for each fact and rule" and avoid speculative scaffolding. A whole LIR variant and the producer hint that feeds it change no output.

#### Root owner

`src/backends/wasm/lir/instructions.rs` (the variant). The producer-side hint is owned by AUD-0033-F07.

#### Suggested correction

Non-authorising. Fix together with AUD-0033-F07: delete `WasmLirStmt::Move` and `prefer_move`, so every local transfer lowers to `Copy` (or a renamed `LocalSet`). Delete the hand-built `Move` emit test.

#### Fix scope and preserved invariants

Emitted bytes are unchanged. Future ownership lowering must consume `ValidatedMemoryPlan`.

#### Required validation

Targeted `backends::wasm` lowering and emit tests.

#### Linked findings

AUD-0033-F07 (producer hint, fix together). AUD-0035-F05 (same reserved-ownership pattern).

#### Resolution 2026-12-03

The LIR uses Copy for this local transfer and retains the emitter test for the same source and destination. The release output comparison, 72 backend tests and five HTML-Wasm CLI cases passed. Interior ownership facts and drop handling retain their existing owners.

## Checked and clean

- **Comparison families.** `IntEq`/`IntNe`, `Ordered{Lt,Le,Gt,Ge}` and `ScalarCompare` look parallel but are distinct. `ScalarCompare` is chosen for numeric and `Byte` operands and carries semantic width and signedness (`hir_to_lir/expr.rs:647-725`). `IntEq`/`IntNe` serve non-numeric carriers such as Bool, Char and choice tags. `Ordered*` serves Char, the only non-numeric ordered type (`operator_policy/comparison.rs` "Characters support full ordering"). This is not redundant. AUD-0036-F05 asks for the distinction to be documented.
- **`support.rs`.** One owner of Wasm numeric capability, shared by lowering and `backend_feature_validation.rs`. No duplicate predicate found in the emitter.
- **`LoadScalar`/`StoreScalar` and `WasmScalarStorageKind::{stride, from_fixed_scalar, for_numeric_scalar}`.** No production producer, but they encode and test the accepted scalar storage contract (`runtime-and-backend-lowering` `Scalar storage and carriers`) that queued plan Phase 7 consumes, and `sections.rs` already accounts for their F16 helper needs. Retained. Their dead-code justification text is wrong (AUD-0036-F02).
- **Checked, proven-safe and fast integer emission** (`checked_integer.rs`). Already consolidated through `resolve_integer_operands`, `IntegerPowerProduct`, `emit_guarded_division` and `emit_guarded_remainder`. Minor, not filed: `emit_fast_native_binary` and `emit_wrapping_integer_multiply` are equivalent native-binary-plus-store wrappers, and the proven-safe branch re-matches an operand shape it has already validated (`:226-270`).
- **Binary16 conversions.** `binary16::emit_f32_to_f16_bits` traps on overflow, while `float_format::emit_f64_to_half_bits` saturates to infinity for the shortest-decimal search and takes an F64 input (double rounding through F32 would be wrong). These are distinct contracts.
- **Bit-mask constants** repeated in `float_power.rs`, `float_remainder.rs` and `float_format.rs`. These are self-contained algorithm ports with licence headers. Sharing constants would cut across port boundaries for cosmetic gain.
- **Precision-to-carrier mappings** in `lir/instructions.rs::float_carrier`, `checked_float.rs` and the range candidate emitter. They differ deliberately in F16 policy (rejection vs the exact F32 carrier in `emit_float_to_string`). Not equivalent.
- **Index planning, type interning and section ordering** (`sections.rs`, `module.rs`, `imports.rs`, `data.rs`, `exports.rs`). One owner per index space, and deterministic.
- **Request validation** of export ids and names (`backend.rs:103-172`). Validates a build-to-backend trust boundary. Kept.

## Limitations

- No builds or tests were run (shared target directory). Every reachability claim rests on repo-wide text search plus following the producer and request-builder call paths.
- The ported numerical algorithm bodies in `float_format.rs` (Ryu f32/f64 and rounding, roughly lines 305-1490 and 1600-1890, plus the renderers from 2235 to the end), `float_power.rs` (lines 80-1206), `float_remainder.rs` (lines 50-270) and `binary16.rs` (lines 60-293) were not line-audited for internal duplication. Coverage is therefore `partial`.
- `hir_to_lir/**` and the test modules were read only as producer and caller evidence.
- No performance is claimed for F01's unconditional debug-string construction: it is unmeasured structural cleanup.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited location in `request.rs`, `result.rs`, `debug.rs`, `backend.rs`, `lir/{instructions,types,function,module}.rs`, `runtime/memory.rs`, `emit/{functions,helpers,exports,instructions,sections,module,float_format,checked_float}.rs` and `projects/html_project/wasm/{request,artifacts}.rs`; grepped `src`, `crates`, `xtask` and `docs` for each debug flag and output, each reserved variant and role, `WasmMemoryPlan` fields and `helper_index`; read the queued Wasm plan Phases 6-11 and `Old owners and paths to remove`; checked bug reports and open findings.
- Result: 6 confirmed (F01, F02, F05, F06, F07, F08), 1 confirmed with correction (F03: Phase 6 helper-generation overlap), 1 rejected (F04: plan-owned dispatcher-loop and flat-block code).
- Open findings remain, so the report stays in `open_audits/`.
- Limitation: static verification only. No builds, tests or Wasm emission were run, and the partial-coverage ported algorithm bodies were not re-read.
