# AUD-0036: Wasm LIR and emission comments

- State: `complete`
- Kind: `Comments`
- Area: `backends.wasm.lir_emission` - Wasm LIR data model, module emission and runtime support (`src/backends/wasm/{lir,emit,runtime}/**` and top-level `src/backends/wasm/*.rs`), excluding `hir_to_lir/**`
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Comments on plan-owned old paths (dispatcher loop, `moth_start`, helper-export booleans, empty `name` section) were read but not filed, because the queued HTML mixed JavaScript/Wasm plan deletes their code.

## What was inspected

Read in full, including every comment and doc comment:

- `src/backends/wasm/mod.rs`, `backend.rs`, `request.rs`, `result.rs`, `debug.rs`, `support.rs`
- `src/backends/wasm/lir/{mod,module,function,types,linkage,instructions,debug_dump}.rs`
- `src/backends/wasm/runtime/{mod,strings,memory,imports}.rs`
- `src/backends/wasm/emit/{mod,module,sections,functions,instructions,exports,imports,data,types,validate,names,helpers,vec_helpers,checked_float,checked_integer}.rs`

Read partially:

- `src/backends/wasm/emit/float_format.rs`: every comment line, plus code at lines 1-305, 1490-1600 and 1892-2235.
- `src/backends/wasm/emit/float_power.rs`, `float_remainder.rs`, `binary16.rs`: headers, local-layout tables and every comment line, plus the code around each comment. Instruction sequences between comments were not line-read.

Context read but not audited, used to check the claims comments make:

- `src/backends/wasm/hir_to_lir/{function,expr,context,ownership,stmt}.rs`
- `src/projects/html_project/wasm/{request,artifacts,export_plan}.rs`
- `crates/moth-lexical/src/numeric/format.rs` (canonical float formatting contract)
- `src/compiler_frontend/ast/expressions/eval_expression/operator_policy/comparison.rs`
- `src/backends/backend_feature_validation.rs` (names cited by emitter comments)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (`Comments as reading landmarks`, `Code style and organisation`)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Target-contract validation`, `Backend-facing compiler handoff`, `Numeric scalar storage and carriers`
- `docs/roadmap/plans/html_project_backend_wasm_final_implementation_plan.md`: `Status`, Phases 6-12, `Old owners and paths to remove`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`, `completed_audits_log.md`, `closed_audits/`: no earlier Comments coverage of this area. AUD-0024 (numeric proofs comments) excludes Wasm LIR emission.
- `docs/bug-reports.md`: no Wasm entry.
- AUD-0035 (Redundancy, same area) proposes deleting several items whose comments are filed here. Each overlapping finding links to it. If the deletion is accepted first, the comment finding is superseded rather than fixed.
- The queued HTML mixed JavaScript/Wasm plan owns removal of the dispatcher loop, `WasmCfgLoweringStrategy`, `moth_start` and helper-export booleans, and the `names.rs` placeholder (Slice 11B). Their comments are not filed.

## Findings

### AUD-0036-F01: Request, result and emit docs describe consumers and gating that do not exist

- State: `closed`
- Kind: `Comments`
- Verification: confirmed with correction - besides tests, `backend.rs:80` reads `result.lir_module` to drive emission; no HTML or diagnostic code reads it. The `target_features` and `emit/mod.rs:43` claims are false as described.

#### Evidence

- `src/backends/wasm/request.rs:17-18`: `target_features` is "Feature toggles for planned Wasm emission/runtime behavior. WHY: lets lowering plan for capabilities before binary emission exists." Binary emission exists (`emit/module.rs`), and HIR-to-LIR lowering never reads `target_features`. Only `backend.rs::validate_feature_flags` and the debug dump read it (repo-wide search).
- `src/backends/wasm/result.rs:10-12`: `lir_module` is "always returned ... WHY: diagnostics, debug output, and HTML/Wasm integration still need direct LIR access." The HTML integration (`src/projects/html_project/wasm/artifacts.rs:140-205`) reads only `wasm_bytes` and two debug strings. No project or diagnostic code reads `lir_module`. Apart from tests, its only reader is the backend's own emission step (`backend.rs:80`), which does not need it on the returned result.
- `src/backends/wasm/emit/mod.rs:43`: `WasmEmitResult::debug_outputs` is "Text diagnostics controlled by backend debug flags." `emit/module.rs:136-146` builds all three texts unconditionally. The flags only decide whether `backend.rs:83-95` copies them afterwards.

#### Counter-explanation tested

These could describe intended future use. But the claims are written in the present tense and justify current structure. A reader trusting `emit/mod.rs:43` would assume emission skips debug work when flags are off and would not see the cost. A reader trusting `result.rs:12` would avoid removing `lir_module` from the result for fear of breaking HTML integration.

#### Violated contract or cost

Style guide: "Keep comments aligned with the current design ... Remove stale comments." These false statements protect dead structure (AUD-0035-F01/F02).

#### Root owner

`src/backends/wasm/request.rs`, `result.rs`, `emit/mod.rs`.

#### Suggested correction

Non-authorising. If AUD-0035-F01/F02 are accepted, delete these comments with the code. Otherwise state the actual consumers: tests read `lir_module`, the emit texts are always built, and lowering does not read `target_features`.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Re-check each claim with a repo-wide search for the field's readers.

#### Linked findings

AUD-0035-F01, AUD-0035-F02.

#### Resolution 2026-12-03

The request documents preflight validation of target feature flags. The result documents lowered LIR and optional encoded bytes. Commit 7f7a940cc removed the debug payload and its copying, so the earlier emission-gating evidence is historical. The remaining feature flag findings stay open.

### AUD-0036-F02: Dead-code allowances name clients that do not exist or no owner at all

- State: `candidate`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `LoadScalar`/`StoreScalar` have no producer outside tests and `stride` has no non-test caller, while the three "Reserved for ..." allowances name no plan or owner.

#### Evidence

- `src/backends/wasm/lir/instructions.rs:496-497` and `:510-511` justify `#[allow(dead_code)]` on `LoadScalar`/`StoreScalar` with "Executed by low-level LIR clients; HIR aggregate places remain gated." No non-test client constructs either variant (no producer in `hir_to_lir`; only `src/backends/wasm/tests/emit/emit_tests.rs`).
- `src/backends/wasm/runtime/memory.rs:42`: `stride` "is exercised below the gated HIR aggregate path". Only tests call it.
- `lir/instructions.rs:270`, `:275`, `:341`: "Reserved for static-data pointer materialization", "Reserved for static-data byte-length materialization", "Reserved for explicit handle-retain operations". None names the plan, phase or owner that will produce the variant.
- By contrast, `memory.rs:61` and `:83` ("No production HIR caller; projected-place lowering is rejected before LIR") and `lir/types.rs:64, 67` state the dead status accurately.

#### Counter-explanation tested

"Low-level LIR clients" might mean tests. Then the text should say so, because the style guide requires lint suppressions to be "justified and documented ... with supported reasoning". A reader would look for a production client that does not exist, or keep the variants because they appear to be in use.

#### Violated contract or cost

Style guide `Warnings and lints`. A misleading justification makes an unused variant look load-bearing during cleanup.

#### Root owner

`src/backends/wasm/lir/instructions.rs`, `runtime/memory.rs`.

#### Suggested correction

Non-authorising. State the true status: "test-only, kept as the scalar storage encoding for plan Phase 7" for `LoadScalar`/`StoreScalar`/`stride`. For the "Reserved" variants, name an owning plan or delete them (AUD-0035-F05).

#### Fix scope and preserved invariants

Comment-only, unless AUD-0035-F05 deletes the variants.

#### Required validation

A search for producers of each variant.

#### Linked findings

AUD-0035-F05.

### AUD-0036-F03: `WasmAbiType::Void` is documented as the unit-return marker, which is no longer true

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - signatures come from native success slots (`hir_to_lir/function.rs:140-149`), `abi_to_val_type` rejects `Void`, and `emit/functions.rs:168-171` silently maps `Void` locals to `i32`.

#### Evidence

- `src/backends/wasm/lir/types.rs:36`: `Void` is "Explicit 'no value' marker used for unit-return functions."
- Signatures take results from the native success slots (`hir_to_lir/function.rs:140-149`), so a unit-returning function has an empty result list, as `docs/compiler-design-overview.md` (`Architectural invariants`: zero results are ordered slots) and plan Phase 7 ("Preserve the delivered no-result contract as an empty result list ... without reintroducing `Void`") require.
- A `Void` in a signature would make emission fail: `emit/types.rs:16-18` rejects `Void`, and `emit/module.rs` interns every signature type through it.
- `Void` actually arises only from `lower_type_to_abi` for Unit-typed locals (`hir_to_lir/context.rs:200`). `emit/functions.rs:168-171` then silently declares those locals as `i32` with no comment, while signatures reject the same type.

#### Counter-explanation tested

The comment may predate native result channels and still be loosely true for "unit values". But it names functions, not values. A maintainer following it could emit `Void` in a signature and get an emission failure, or reintroduce the `Void` result carrier the plan forbids.

#### Violated contract or cost

Style guide: comments use the current design. The unexplained `Void => ValType::I32` local mapping looks like a bug next to `abi_to_val_type`'s rejection.

#### Root owner

`src/backends/wasm/lir/types.rs`, `emit/functions.rs`.

#### Suggested correction

Non-authorising. Say that `Void` marks Unit-typed locals only and never appears in a signature. Add one line at `functions.rs:169` explaining that Unit locals get a placeholder `i32` slot that is never read.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Confirm with a search that no producer places `Void` in `WasmLirSignature`.

#### Linked findings

None.

#### Resolution 2026-12-03

The ABI docs distinguish the Unit local placeholder from the empty ABI result list.

### AUD-0036-F04: Runtime helper docs use a stale drop-site term and misstate the live release export

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `possible_drop` appears only in this comment, `Release` is always exported as `moth_release` (`HtmlWasmHelperExports::all_enabled`, called from `js_bootstrap.rs:55`), and both helpers emit a bare `return`.

#### Evidence

- `src/backends/wasm/runtime/strings.rs:57`: `DropIfOwned` is "Conditional drop hook used at `possible_drop` sites." The term `possible_drop` appears nowhere else in the repository. The actual producer emits it at borrow-checker advisory drop sites of kind `BlockExit`, `Return` and `Break` (`hir_to_lir/ownership.rs:9-49`). The doc also omits that the helper is an unconditional no-op (`emit/helpers.rs:692-696`).
- `runtime/strings.rs:55`: `Release` is "Reserved release helper for ownership tuning." It is not reserved. The HTML export plan always requests it (`src/projects/html_project/wasm/export_plan.rs:68`, `export_release: true`), so it is exported as `moth_release` to page JavaScript, and it does nothing.
- `runtime/strings.rs:1`: the header calls the enum "Runtime helper identifiers shared by the Wasm emitter and runtime" and documents only string layouts. The enum also covers allocator, vec, float power, remainder, binary16 and formatting helpers, and there is no runtime separate from the emitter that synthesises them.

#### Counter-explanation tested

"Reserved" might mean "semantically reserved". But a host-visible export is part of the ABI, and a reader who believes it is unused may drop it and break `moth_release` callers. Readers who search for `possible_drop` find nothing.

#### Violated contract or cost

Style guide: "Comments use current type, module and stage names." The memory contract also matters here: these helpers do not realise `ValidatedMemoryPlan`, and the docs should not imply they do.

#### Root owner

`src/backends/wasm/runtime/strings.rs`.

#### Suggested correction

Non-authorising. Name the borrow-checker advisory drop sites and state that both helpers are no-ops. Say that `Release` is exported as `moth_release` for the HTML glue. Make the header describe the whole helper set, leaving the string layouts as one part.

#### Fix scope and preserved invariants

Comment-only. A file rename belongs to Style.

#### Required validation

Read `hir_to_lir/ownership.rs` and the export plan, and confirm both helpers' emitted bodies are `return`.

#### Linked findings

AUD-0035-F03 (string layout ownership).

#### Resolution 2026-12-03

The runtime helper comments describe the advisory drop sites, current no-op bodies and the live moth_release export.

### AUD-0036-F05: Why LIR has three comparison families is not documented

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `IntEq`/`IntNe` and `Ordered*` carry no doc comments and `emit_ordered_compare` uses signed integer opcodes, so the Char-only constraint lives only in the producer.

#### Evidence

- `src/backends/wasm/lir/instructions.rs:345-354` (`IntEq`, `IntNe`) and `:472-491` (`OrderedLt`..`OrderedGe`) have no doc comments. `ScalarCompare` (`:355-363`) says it compares "after applying their declared widths and signedness".
- The selection rule lives only in the producer (`hir_to_lir/expr.rs:647-760`). Numeric and `Byte` operands always take `ScalarCompare`. `IntEq`/`IntNe` handle non-numeric carriers (Bool, Char, choice tags). `Ordered*` handle Char, the only non-numeric ordered type (`operator_policy/comparison.rs`). `emit_ordered_compare` uses signed `i32` opcodes, which is correct for Char scalar values but wrong for unsigned numerics, so the split carries a correctness constraint.

#### Counter-explanation tested

A reader could recover the rule by reading the producer and the comparison policy. That is exactly the non-local tracing the style guide asks comments to save. During this audit's own Redundancy run, the families first looked like a consolidation candidate.

#### Violated contract or cost

Style guide: explain "invariants ... and project-specific or widely shared behaviour" at the declaration. Without it, someone may route an unsigned numeric comparison through `OrderedLt` and get signed results.

#### Root owner

`src/backends/wasm/lir/instructions.rs`.

#### Suggested correction

Non-authorising. Add short doc comments: `IntEq`/`IntNe` and `Ordered*` are for non-numeric carriers (Bool, Char, tags), with signed carrier ordering valid only for Char. Numeric and `Byte` operands must use `ScalarCompare`.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Check against `hir_to_lir/expr.rs` comparison lowering.

#### Linked findings

AUD-0035 `Checked and clean` (comparison families).

#### Resolution 2026-12-03

Each comparison family documents its carriers and the domain-aware scalar operation.

### AUD-0036-F06: `StringFromFloat` does not point to the canonical float-formatting contract it must match

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `emit_string_from_float` and its renderers carry no comments linking the hand-encoded thresholds and signed-zero branch to `crates/moth-lexical/src/numeric/format.rs`.

#### Evidence

- `src/backends/wasm/emit/float_format.rs:1910-2155` (`emit_string_from_float`) and the renderers from `:2156` on have no comments apart from the local-layout note at `:1892-1893`. Each of these encodes a language contract:
  - the 16/32/64 precision selector trap (`:1928-1941`)
  - `-0.0` normalised to `0` (`:1968-1972`)
  - exponent form when `abs >= 1e21` or `< 1e-6` (`:2019-2025`), with zero forced to fixed (`:2026-2030`)
  - writing the finalized `{ptr, len}` handle directly rather than through `StringFinish` (`:2120-2130`)
- The canonical owner is `crates/moth-lexical/src/numeric/format.rs:1-30`, which lists these rules and holds the threshold constants. The Wasm file header (`:1-7`) cites only the upstream Ryu port.

#### Counter-explanation tested

The thresholds are recognisable to someone who knows the contract, and tests compare against `format_finite_float`. But nothing in the emitter tells a maintainer that these constants and the signed-zero branch are bound to `moth_lexical`, so a change to the canonical contract has no breadcrumb into hand-encoded Wasm.

#### Violated contract or cost

Style guide: explain "project-specific or widely shared behaviour" and the "downstream consumers" a reader needs. Compile-time, JavaScript and Wasm formatting must agree, so a silent drift becomes a cross-backend output difference.

#### Root owner

`src/backends/wasm/emit/float_format.rs`.

#### Suggested correction

Non-authorising. Add a doc comment on `emit_string_from_float` naming `moth_lexical::numeric::format` as the contract owner, plus short landmarks at the selector check, the signed-zero branch, the style thresholds and the direct handle write.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Compare each landmark with `crates/moth-lexical/src/numeric/format.rs`.

#### Linked findings

AUD-0035-F03 (direct handle-layout write).

#### Resolution 2026-12-03

The lexical formatter owns finite text. The Wasm formatter writes the runtime handle layout separately. The internal precision, zero and style landmarks point to the text contract.

### AUD-0036-F07: `support.rs` cites a decision label, "D5", that no current document defines

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `D5` is defined nowhere under `docs/`; it entered with commit `86f88031` and survives only here and in one test comment.

#### Evidence

- `src/backends/wasm/support.rs:62`: "fast and ordinary arithmetic share one support surface (D5)."
- No document under `docs/` defines a decision `D5` for fast-math support. The label came in with commit `86f88031` ("constraints and fast math directive") from a plan that has since been retired, so the reference cannot be resolved.

#### Counter-explanation tested

The sentence before the label states the rule itself, so the label only adds a pointer. But it points nowhere, and a reader will search the roadmap for it and find nothing.

#### Violated contract or cost

Style guide: keep comments aligned with the current design. Dangling references to abandoned plans are noise.

#### Root owner

`src/backends/wasm/support.rs`.

#### Suggested correction

Non-authorising. Drop "(D5)" or replace it with the permanent owner of the fast-math support rule (the canonical numeric or constraint reference that now holds it).

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

`grep -rn "D5" docs/` to confirm no definition exists.

#### Linked findings

The same label in a test is reported as an incidental lead, outside this area.

#### Resolution 2026-12-03

The support and regression-test comments retain the rule and remove its retired decision label.

### AUD-0036-F08: `emit/mod.rs` does not map the emission pipeline or the runtime-helper files

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `emit/mod.rs:1-6` names only the numeric files and omits the plan-then-sections flow, helper synthesis (`helpers.rs`, `vec_helpers.rs`, `float_format.rs`), `names.rs` and `types.rs`.

#### Evidence

- `src/backends/wasm/emit/mod.rs:1-6` names `instructions`, `checked_integer`, `checked_float`, `binary16` and the power/remainder helpers. It omits:
  - the principal data flow: `module.rs` drives `sections.rs::build_emit_plan` (index spaces, helper selection, static layout), then per-section builders (`imports`, `exports`, `functions`, `data`), then optional `validate`
  - that runtime helpers are synthesised here as plain Wasm functions (`helpers.rs`, `vec_helpers.rs`, `float_format.rs`)
  - `names.rs` (a placeholder) and `types.rs`
  - the bulk-memory assumption the helpers rely on

#### Counter-explanation tested

Each file has its own header, and `module.rs` reads as a sequence. But the style guide asks that a reader understand "the module's responsibilities and important files by opening `mod.rs` first". The helper synthesis in particular is non-obvious: a new reader would look for a runtime library under `runtime/`, which holds only identifiers.

#### Violated contract or cost

Style guide `Code style and organisation` (mod.rs structural map).

#### Root owner

`src/backends/wasm/emit/mod.rs`.

#### Suggested correction

Non-authorising. Extend the header with three or four lines covering the plan-then-sections flow, runtime helper synthesis (and that `runtime/` only names helpers), and the bulk-memory requirement.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read `module.rs` to confirm the stated order.

#### Linked findings

AUD-0035-F02 (bulk-memory assumption currently documented on an inert flag).

#### Resolution 2026-12-03

The module map follows plan construction, section and helper emission, optional names and byte validation. It documents the bulk-memory instruction used by string and vector helpers.

### AUD-0036-F09: Narration, duplicated comments and one misleading stage phrase in the orchestration layer

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the duplicated WHAT/WHY pairs, history line and restating comment are present, and `lir/instructions.rs:3-4` names the wrong stage for the target-contract gate; only the stage misnaming carries real cost, the rest is low-impact noise.

#### Evidence

- `src/backends/wasm/backend.rs:29-30` and `:104-105` repeat the same WHAT/WHY ("fail fast" / "reject request/contract issues ... deterministic diagnostics") for one call and its callee.
- `backend.rs:63-64` is history, not intent: "keeps debug and diagnostics workflows stable while emission matures".
- `backend.rs:202-203` duplicates `request.rs:106-107` word for word.
- `emit/helpers.rs:31-32` restates the code ("helpers share one bump-allocation/global model ... without ownership-specific specialization").
- `lir/instructions.rs:3-4` says unsupported families "remain gated before HIR lowering". The gate is target-contract validation after HIR (compiler-design-overview `Target-contract validation`) and before HIR-to-LIR lowering, so "before HIR lowering" names the wrong stage.

#### Counter-explanation tested

These lines are short and mostly harmless. The stage misnaming is not harmless: it points readers at AST-to-HIR for a check that lives in `backend_feature_validation.rs`. The others are low-impact and grouped here so one pass removes them.

#### Violated contract or cost

Style guide: "Do not narrate syntax, repeat a descriptive name or paraphrase a clear signature", "Remove ... implementation history", and use current stage names.

#### Root owner

`src/backends/wasm/backend.rs`, `emit/helpers.rs`, `lir/instructions.rs`.

#### Suggested correction

Non-authorising. Delete the duplicate and history lines. Reword the `instructions.rs` header to "gated by target-contract validation before HIR-to-LIR lowering".

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

None beyond review.

#### Linked findings

None.

#### Resolution 2026-12-03

The orchestration comments name target-contract and shape validation before Wasm HIR-to-LIR lowering and describe request preflight once. Commit 7f7a940cc removed the historical narration and bulk-memory flag text. The helper comment still records the shared heap and allocator model.

## Checked and clean

- `support.rs` module and function docs, apart from the "D5" label: they state the single-owner capability rule and why `None` means rejection. Verified against `backend_feature_validation.rs` usage.
- `lir/instructions.rs` numeric payload docs (`WasmFastStoreConversion`, `IntegerCheckMode`, `WasmCheckedIntegerOperation`, `WasmFastIntegerOperation`, range candidate types, `CheckedIntegerOp`, `FastIntegerOp`, `RangeCandidate`). They explain the checked, proven-safe and fast split, why scratch never implies check state, and why the range candidate widens to I64. All consistent with `checked_integer.rs` and the range emitters.
- The `checked_integer.rs` header and per-function WHY comments (shared division and remainder guards, power loop, wrapping negation). The reference to `fast_numeric_trap_codes` resolves (`compiler_frontend/hir/numeric.rs`, `constraint_facts/proof.rs`).
- `emit/instructions.rs:666-667` cites `validate_wasm_range_candidate_domains` and `stmt.rs lower_float_range_candidate`. Both exist (`backend_feature_validation.rs:656`, `hir_to_lir/stmt.rs:850`).
- `checked_float.rs` header and `emit_finite_float_check`: the explanation of signed zero preserved via `local.tee` is accurate.
- `binary16.rs`, `float_power.rs`, `float_remainder.rs` and the `float_format.rs` Ryu comments: the port provenance, licence notices, local-layout tables and interval reasoning are accurate where checked.
- Helper safety comments in `helpers.rs` and `vec_helpers.rs` (wraparound traps, grow-before-publish in `Alloc`, UTF-8 byte comparison rationale): each matches the instruction sequence below it.
- `emit/module.rs` section-order comments and the deliberate absence of a start section: accurate.
- `request.rs` docs on `WasmFunctionEmissionPolicy` and `WasmTargetFeatures::enable_runtime_ownership` (no `ValidatedMemoryPlan` consumption) are accurate. Their code is plan-owned or covered by AUD-0035.

## Limitations

- No builds or tests were run. Every claim is verified by reading code and searching the repository.
- Instruction sequences between comments in `float_format.rs` (Ryu bodies roughly lines 305-1490 and 1600-1890, renderers from 2235 on), `float_power.rs`, `float_remainder.rs` and `binary16.rs` were not line-read, so missing-intent gaps inside those algorithm bodies were not assessed. Coverage is therefore `partial`.
- `hir_to_lir/**` and the test modules were read only to verify claims.
- Comments on plan-owned deletions (dispatcher loop, `moth_start`, helper-export booleans, `names.rs` placeholder) were not filed.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited comment and the code it describes in `request.rs`, `result.rs`, `backend.rs`, `support.rs`, `lir/{instructions,types}.rs`, `runtime/{memory,strings}.rs`, `emit/{mod,module,functions,types,helpers,instructions,float_format}.rs`, `hir_to_lir/function.rs`, `projects/html_project/wasm/{export_plan,js_bootstrap}.rs` and `crates/moth-lexical/src/numeric/format.rs`; grepped the repository for `lir_module`, `target_features`, `possible_drop`, `moth_release`, `D5` and the scalar storage variants; checked the queued Wasm plan, bug reports and open findings.
- Result: 8 confirmed (F02-F09), 1 confirmed with correction (F01: `lir_module` reader), 0 rejected.
- Limitation: static verification only. No builds or tests were run, and the partial-coverage algorithm bodies were not re-read.
