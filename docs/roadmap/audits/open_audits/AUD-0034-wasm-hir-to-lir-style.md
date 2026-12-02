# AUD-0034: Wasm HIR-to-LIR style

- State: `complete`
- Kind: `style`
- Area: `backends.wasm.hir_to_lir` - HIR to Wasm LIR lowering under `src/backends/wasm/hir_to_lir/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. No clippy or rustfmt run; findings are presentation and structure only.`

## What was inspected

Audited in full, reading every function and following the normal path (module -> function -> statement/expression/terminator) and the error paths (`InfrastructureFailure` returns and `compiler_bug!` arms):

- `src/backends/wasm/hir_to_lir/mod.rs`
- `src/backends/wasm/hir_to_lir/module.rs`
- `src/backends/wasm/hir_to_lir/context.rs`
- `src/backends/wasm/hir_to_lir/function.rs`
- `src/backends/wasm/hir_to_lir/imports.rs`
- `src/backends/wasm/hir_to_lir/exports.rs`
- `src/backends/wasm/hir_to_lir/static_data.rs`
- `src/backends/wasm/hir_to_lir/ownership.rs`
- `src/backends/wasm/hir_to_lir/expr.rs`
- `src/backends/wasm/hir_to_lir/stmt.rs` (except the numeric-proof query, see Limitations)
- `src/backends/wasm/hir_to_lir/terminator.rs`

Context read but not audited: `src/backends/wasm/backend.rs`, `src/backends/wasm/support.rs`, `src/backends/wasm/lir/instructions.rs` (selected types), `src/compiler_frontend/hir/module.rs:488-492`, `src/backends/backend_feature_validation.rs:1322-1400`, and caller evidence in `src/backends/wasm/tests/lowering/lowering_tests.rs`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`.
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Target-contract validation`, `Backend-facing compiler handoff`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for this area. AUD-0025 (Style) covered the numeric-proof query in `hir_to_lir/stmt.rs` only.
- `docs/roadmap/open-audit-findings.md`, `docs/roadmap/completed_audits_log.md`, `docs/bug-reports.md`: no overlapping Wasm lowering style entries.
- AUD-0033 (Redundancy, same area, same sweep) files the duplicated ownership and dead paths. Style findings below avoid restating them; links are given where a fix would touch the same code.
- `docs/roadmap/plans/html_project_backend_wasm_final_implementation_plan.md` (`queued`): Phase 6 restructures LIR blocks and Phase 10 removes `AllFunctions`. Findings avoid code that only exists for those shapes.

## Findings

### AUD-0034-F01: `lower_binary_expression` duplicates the equality arms and re-matches operators it already split

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - the `Eq` and `Ne` arms (`expr.rs:648-711`) differ only in three variant names, and the ordered arm re-matches `op` with an impossible `_ => compiler_bug!` arm while `scalar_comparison_op` already maps the same family.

#### Evidence

`src/backends/wasm/hir_to_lir/expr.rs:625-816`:

- The `Eq` arm (`648-679`) and `Ne` arm (`680-711`) are 32-line copies differing in three tokens (`StringEq`/`StringNe`, `WasmScalarComparisonOp::Eq`/`Ne`, `IntEq`/`IntNe`). Both call `scalar_comparison_types` and repeat the three-way choice string, scalar, integer-tag.
- The ordered arm (`712-775`) handles `Lt | Le | Gt | Ge`, then for the non-scalar fallback re-matches `op` (`738-763`) with a `_ => compiler_bug!("ordered branch already filtered non-ordered operators")` arm, inside a further `match lhs_abi`.
- The scalar path in the same arm already maps operators through `scalar_comparison_op` (`894-907`), so the file has two operator-to-LIR mappings for one family.

#### Counter-explanation tested

Spelling each arm out keeps every LIR statement visible. The cost is that a fix to the equality selection order (for example adding Byte or Char to scalar comparison) must be made twice in lockstep, and the nested re-match needs an impossible arm that exists only because the outer match was not used. Nearby code in the same file (`scalar_comparison_op`) shows the mapping-helper alternative already accepted.

#### Violated contract or cost

Style guide `Match readability` and `Readable Rust style`: large matches extract branch handling into named helpers rather than repeating it. Reviewers must diff two arms by eye to confirm they agree.

#### Root owner

`src/backends/wasm/hir_to_lir/expr.rs`.

#### Suggested correction

Merge `Eq | Ne` into one arm that selects the string, scalar or integer-tag statement through a small helper keyed by the operator. Extract the ordered non-scalar fallback into a named helper returning the `Ordered*` statement, so the impossible re-match arm disappears.

#### Fix scope and preserved invariants

Preserve operand evaluation order (both operands lowered before the match), string-before-scalar selection, and identical LIR output.

#### Required validation

Wasm lowering unit tests, HTML-Wasm comparison and string-equality fixtures.

#### Linked findings

None.

### AUD-0034-F02: `lower_expression` is one long match with an inline literal decoder

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - `lower_expression` spans `expr.rs:37-308` with the 84-line `FixedScalar` decoder inlined at `47-130`, while the cast arm already delegates to named helpers.

#### Evidence

`src/backends/wasm/hir_to_lir/expr.rs:37-308` is a single 270-line match. The `FixedScalar` arm (`47-130`) is an 84-line nested match decoding each scalar width with its own `ok_or_else`/`map_err` error construction. Arms are ordered literal, variant, route, literal, literal, string, place, operator, collection, map, cast, Dec, rejected shapes, with landmark comments only on some unreachable arms. Every successful arm ends with the same `ExprLoweringOutput { value, prefer_move: false }` literal.

#### Counter-explanation tested

A complete expression-kind dispatch is a coherent operation and the style guide permits long functions of that kind. The issue is not length but that one arm is a separate operation (decode one fixed scalar literal into a constant statement) inlined into the dispatcher, and that the arms are not grouped by meaning. The cast arm (`251-294`) already delegates to named helpers, which shows the intended shape.

#### Violated contract or cost

Style guide `Match readability`: group large matches by meaning and extract large branch bodies. A reader scanning for a supported expression kind must scroll past the literal decoder.

#### Root owner

`src/backends/wasm/hir_to_lir/expr.rs`.

#### Suggested correction

Extract `lower_fixed_scalar_literal` (the `47-130` body) and group the remaining arms with short landmarks: literals, strings, places, operators and casts, then rejected shapes together. If AUD-0033-F07 removes `prefer_move`, the repeated result literal disappears too.

#### Fix scope and preserved invariants

Preserve the range and validity checks per scalar width, the F16-as-F32 constant, and every `compiler_bug!` reason text that names its validator.

#### Required validation

Wasm lowering unit tests and HTML-Wasm numeric literal fixtures.

#### Linked findings

AUD-0033-F01 (variant arm), AUD-0033-F07 (`prefer_move`).

### AUD-0034-F03: Export wrapper synthesis is one long loop body with a hand-rolled local allocator

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - `synthesize_export_wrappers` performs resolution, F16 canonicalisation and assembly in one loop body and mints local ids by hand three times.

#### Evidence

`src/backends/wasm/hir_to_lir/exports.rs:16-199` (`synthesize_export_wrappers`) runs one 150-line loop body that: resolves the export name and rejects duplicates (`32-49`); resolves the LIR target, its signature, the HIR function and its entry block (`51-99`); allocates parameter locals (`103-117`); canonicalises F16 parameters (`119-153`); allocates result locals (`155-166`); and assembles the wrapper function and export (`168-196`). Local ids are minted three times by the same `WasmLirLocalId(next_local_id); next_local_id += 1; locals.push(...)` sequence (`105-109`, `140-147`, `157-165`), which restates `WasmFunctionLoweringContext::alloc_local` (`context.rs:133-151`). The wrapper id comes from zipping an open range with the export list (`29-31`).

#### Counter-explanation tested

The wrapper cannot use `WasmFunctionLoweringContext` because that context requires a HIR function and mutable module borrow. That explains the separate allocator but not repeating it inline three times inside one loop body, nor mixing target resolution with LIR assembly.

#### Violated contract or cost

Style guide `Readable Rust style` and `Function size`: the main function should read as named steps. The F16 boundary rule, the one semantically interesting part, is buried mid-loop between allocation blocks.

#### Root owner

`src/backends/wasm/hir_to_lir/exports.rs`.

#### Suggested correction

Split into named steps: resolve one export target (name, LIR id, signature, HIR parameters), build one wrapper (a tiny local allocator struct used for params, F16 temps and results), then register the export. Use an explicit wrapper id from `functions.len()` per iteration.

#### Fix scope and preserved invariants

Preserve parameter locals first (Wasm parameter indices), F16 rounding before the call, duplicate-name `compiler_bug!`, and output order.

#### Required validation

Export-wrapper and F16 export unit tests, HTML-Wasm export fixtures.

#### Linked findings

AUD-0033-F08 (entry-block and parameter-type lookups in this function).

### AUD-0034-F04: HIR records are cloned to work around borrows the HIR lifetime already avoids

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - `block_by_id_or_error` ties its result to `&WasmLirLoweringContext` although `hir_module` is a `&'a HirModule` copied out elsewhere, so the per-block clone at `function.rs:76-80` and the function clones at `module.rs:86-91` are avoidable borrows.

#### Evidence

- `function.rs:76-80` clones each whole `HirBlock` (statements, locals, terminator) "so we can mutably borrow function context while lowering". The borrow conflict exists only because `block_by_id_or_error` (`function.rs:243-260`) returns a reference tied to `&WasmLirLoweringContext` rather than to the `&'b HirModule` the context holds. `expr.rs:42` and `stmt.rs:48` already copy the `hir_module` reference out of the context to read HIR while lowering mutably.
- `module.rs:86-91` clones every `HirFunction` in the module, then filters, to build the selected list, and clones the selection's block set. `register_function_maps` and the lowering loop only read them.

#### Counter-explanation tested

Clones can be the simplest answer to a real lifetime coupling. Here the HIR is immutable and outlives lowering, so borrowing (`&'b HirBlock`, `Vec<&HirFunction>`, `&FxHashSet<BlockId>`) needs no design change. No speedup is claimed.

#### Violated contract or cost

Style guide `Copies and cloning`: prefer borrowing when the ownership contract allows it. The comment states a constraint that is an artefact of the helper signature, which misleads maintainers.

#### Root owner

`src/backends/wasm/hir_to_lir/function.rs` and `module.rs`.

#### Suggested correction

Make the block resolver take the `&HirModule` reference, iterate borrowed blocks, and select functions as references. Drop the misleading comment.

#### Fix scope and preserved invariants

Preserve sorted function order and lowering order. The AllFunctions clone path is left to plan Phase 10.

#### Required validation

Wasm lowering unit tests.

#### Linked findings

AUD-0033-F08.

### AUD-0034-F05: Range-candidate lowering replaces named HIR fields with positional arrays

- State: `candidate`
- Kind: `style`
- Verification: confirmed (2026-12, independent verifier) - `stmt.rs:152-167` repacks named `RangeCandidate` fields into same-typed positional arrays that four functions destructure by position.

#### Evidence

`stmt.rs:152-167` destructures the named `RangeCandidate` fields and repacks them as `[*current, *step, *end]` and `[candidate_result.local(), in_range_result.local()]`. `lower_range_candidate` (`735-748`), `lower_integer_range_candidate` (`757-765`), `lower_float_range_candidate` (`850-858`) and `resolve_range_candidate_destinations` (`919-926`, returning `[WasmLirLocalId; 2]`) then destructure them again by position.

#### Counter-explanation tested

Arrays keep four signatures short. But all three inputs are `HirValueId` and both outputs are `LocalId`, so a transposition type-checks. The HIR statement already offers named fields, and the LIR `RangeCandidate` statement uses named fields too.

#### Violated contract or cost

Style guide `Avoid clever Rust`: prefer named structs over position-dependent tuples. Every reader must remember array order across four functions.

#### Root owner

`src/backends/wasm/hir_to_lir/stmt.rs`.

#### Suggested correction

Introduce a small stage-local input struct (current, step, end, inclusive, domain, candidate and in-range result locals) built once from the HIR statement, and a named destinations struct.

#### Fix scope and preserved invariants

Preserve operand evaluation order current, step, end and identical LIR.

#### Required validation

HTML-Wasm range loop fixtures and lowering unit tests.

#### Linked findings

None.

### AUD-0034-F06: Long paths are spelled inline instead of imported

- State: `candidate`
- Kind: `style`
- Verification: confirmed with correction - the listed sites number thirteen, not twelve; the style guide's `Imports` rule is explicit and `TypeId` is already imported at `expr.rs:16`.

#### Evidence

Thirteen inline crate paths in signatures and bodies:

- `context.rs:123` (`WasmFunctionLinkage::Internal`)
- `module.rs:28` (`WasmLirModule` return type)
- `function.rs:141-142` (`HirFunctionReturnContract`), `function.rs:228` and `232` (`hir::utils` helpers), `function.rs:247` (`HirBlock` return type)
- `expr.rs:145` and `148` (`HirVariantCarrier`), `expr.rs:820-821` (`TypeId`, which `expr.rs:16` already imports)
- `terminator.rs:165` and `292` (`WasmLirBlockId` return types)

#### Counter-explanation tested

Inline paths can signal a one-off foreign owner. These are core types used in signatures, and in `expr.rs` the type is already imported, so the long spelling adds noise without signalling anything.

#### Violated contract or cost

Style guide `Imports`: import long paths at module scope, including types used only in signatures.

#### Root owner

The listed files.

#### Suggested correction

Add the module-scope imports and use the short names.

#### Fix scope and preserved invariants

Mechanical, no behaviour change.

#### Required validation

`cargo check` and clippy.

#### Linked findings

None.

## Checked and clean

- `mod.rs`: short map of the child modules, stating that emission stays in `emit/`.
- `module.rs` orchestration reads as named steps (select, map ids, register imports, lower, wrap exports).
- `lower_function` reads as allocate locals, allocate blocks, lower statements, drops and terminator. The `loop_step_trap` flag is explained locally.
- `stmt.rs` checked and fast integer paths: named helpers (`lower_integer_operands`, `integer_operation_destination`, `allocate_power_scratch`, `uses_32_bit_product_scratch`) and intent comments on aliasing and scratch policy.
- `lower_call_callee` documents why it is the single callee owner and groups unreachable targets with their validators.
- `terminator.rs` main match: each unreachable arm names its validator, and NeverCall and AssertFailure explain the trailing `Trap`.
- `static_data.rs`, `ownership.rs`, `imports.rs::ensure_host_import`: small, single-purpose and named for their step.
- Failure lanes: unreachable shapes use `compiler_bug!` with the gating validator named. Inconsistent backend inputs use `InfrastructureFailure`. No `unwrap`, debug printing or lint suppression in the area.
- Naming: descriptive throughout, except the `ty` parameter of `alloc_local` (`context.rs:136`), which mirrors the LIR field name and was not worth a finding.

## Limitations

- The numeric-proof query in `lower_checked_integer_operation` (`stmt.rs:338-351`) was excluded as covered by AUD-0025.
- `RouteConstruct` handling (`expr.rs:161-164`) is Wire/Route-only and excluded by the sweep's syntax-migration rule.
- Flat-block allocation and `Jump`/`Branch` terminators (plan Phase 6) and the `AllFunctions` path (plan Phase 10) were read for context but not judged.
- Duplicated ownership, dead paths and parallel state are filed under AUD-0033 rather than here.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited location in `hir_to_lir/{expr,stmt,exports,function,module,context,terminator}.rs` and the style guide `Imports` rule; checked the borrow lifetimes behind F04, the queued Wasm plan, bug reports and open findings.
- Result: 5 confirmed (F01-F05), 1 confirmed with correction (F06: site count), 0 rejected.
- Limitation: static verification only. No builds, clippy or tests were run.
