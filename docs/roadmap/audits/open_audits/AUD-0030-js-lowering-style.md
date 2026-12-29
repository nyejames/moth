# AUD-0030: JS lowering style

- State: `complete`
- Kind: `Style`
- Area: `backends.js.lowering` - top-level JS backend lowering modules `src/backends/js/*.rs` (emitter, js_statement, js_expr, js_function, js_calls, reachability, value_use, symbols, identifiers, lookups, output, mod), excluding `runtime/**`, `package_bindings/**`, `numeric_carrier.rs` and `tests/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit.` The `RouteConstruct` arm of `lower_expr` is Wire/Route-only and was excluded under the sweep's syntax-migration exclusion. Redundancy concerns in the same files are recorded separately in AUD-0029 and not repeated here.

## What was inspected

Read in full, including every public entry point, the main path (`lower_hir_to_js` → `lower_module` → `emit_function` → structured or dispatcher body) and the error paths (failed lookups, structured-shape rejection and dispatcher fallback):

- `src/backends/js/mod.rs`
- `src/backends/js/emitter.rs`
- `src/backends/js/js_statement.rs`
- `src/backends/js/js_expr.rs`
- `src/backends/js/js_function.rs`
- `src/backends/js/js_calls.rs`
- `src/backends/js/reachability.rs`
- `src/backends/js/value_use.rs`
- `src/backends/js/symbols.rs`
- `src/backends/js/identifiers.rs`
- `src/backends/js/lookups.rs`
- `src/backends/js/output.rs`

Context read but not audited:

- `src/backends/js/numeric_carrier.rs`: the `classify` error returns and `fixed_literal`.
- `src/compiler_frontend/hir/{utils,patterns,module,statements}.rs`, for helper and type shapes.
- Tests as caller evidence: `src/backends/js/tests/{support,symbols,emission_policy}.rs`. All five `JsEmitter::new` call sites (one production, four tests) were checked by grep.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full) and the cheatsheet structure.
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md` and `docs/roadmap/audit-kinds/style.md`.
- `docs/compiler-design-overview.md`: the opening authority text, `Architectural invariants`, `Diagnostics and deterministic identity` > `Diagnostic lanes` (by reference through the style guide), `Target-contract validation` and `Backend-facing compiler handoff`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` has no `backends.js.lowering` row. AUD-0025 (numeric proofs style) covered only the proof query sites and did not examine structured lowering, indentation or `lower_module`.
- `docs/roadmap/open-audit-findings.md` has no open candidate findings. AUD-0029 (this area, Redundancy) is concurrent and its findings are distinct.
- `docs/roadmap/completed_audits_log.md` and the closed reports have no JS lowering style resolutions.
- `docs/bug-reports.md` has no JS lowering entry.

## Findings

### AUD-0030-F01: Structured-lowering eligibility uses `InfrastructureFailure` as a shape signal and discards every error

- State: `closed`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `choose_control_flow_strategy` maps every `Err(_)` to `Dispatcher` (line 165), the shape rejections are `InfrastructureFailure::internal` values, and `emit_structured_if`/`emit_structured_invoke` propagate the same values with `?`.

#### Evidence

- `src/backends/js/js_function.rs:137-168`: `choose_control_flow_strategy` runs `inspect_match_termination` or `inspect_branch_termination` and maps any `Err(_)` to `ControlFlowStrategy::Dispatcher` (line 165).
- The inspection functions build their "this CFG shape is not structured" answers as `InfrastructureFailure::internal(...)`:
  - `js_function.rs:597-602` (shared non-merge block)
  - `643-646` (unsupported terminator)
  - `679-682` (different merge targets)
  - `710-715` (no arms)
  - `734-737` (unsupported pattern)
- The same `Result` also carries genuine internal failures: `block_by_id` misses (`js_function.rs:604`, `lookups.rs:58-68`) and numeric classification errors through `invoke_failure_edge_is_live` (`js_function.rs:624`, `reachability.rs:32-46`, `numeric_carrier.rs` `classify`). `choose_control_flow_strategy` swallows these silently and switches strategy.
- The emitters later reuse the same functions (`emit_structured_if` at 320-322, `emit_structured_invoke` at 387-400). There, the same shape answers do propagate as hard failures, so one error value means "try the dispatcher" in one caller and "abort lowering" in another.

#### Counter-explanation tested

The swallowed real failures are not lost, because the dispatcher hits the same missing block or classification error and reports it. That is true, and it is why this is a Style finding, not Correctness. But the reader still cannot tell, from the signature or the call site, which `Err` values are expected shape rejections and which are internal faults. The error then surfaces in a different code path from where it arose. A typed result also costs nothing: `BranchTermination` already exists as the enum for this answer.

#### Violated contract or cost

Style guide > `Diagnostics` and `Review names, errors and local Rust habits`: keep `InfrastructureFailure` and `compiler_bug!` lanes visibly separate and "do not hide failures behind broad fallbacks". Maintenance cost: anyone adding an inspection rule has to know that its `InfrastructureFailure` text never reaches a user in one caller but does in another. A future genuine failure added to inspection would silently change the emitted control-flow shape.

#### Root owner

The structured-shape inspection in `src/backends/js/js_function.rs`.

#### Suggested correction

Non-authorising. Have inspection return a typed shape answer, for example `Result<Option<BranchTermination>, InfrastructureFailure>` or a small `StructuredShape::{Supported(..), Unsupported(reason)}`. Real lookup and classification failures then propagate with `?`, and only `Unsupported` selects the dispatcher. The emit-time callers turn `Unsupported` into their internal failure explicitly.

#### Fix scope and preserved invariants

Identical strategy selection and emitted code for valid HIR. Preserve the dispatcher fallback for every currently unsupported shape and deterministic output.

#### Required validation

`src/backends/js/tests/control_flow.rs` and the JS golden cases that pin structured versus dispatcher output.

#### Linked findings

None.

#### Resolution 2026-12-29

Accepted as a style correction. Independent Rust and fixture review found no required changes. `BranchShape::Unsupported` selects the dispatcher during inspection. Lookup and numeric classification failures propagate instead. Plain relational patterns still use the dispatcher. No change to symbol construction or performance claim.

Focused cloud verification compared the reviewed three-file patch `b2ba70109fc26b1870f992871f89f35421f17ee4` with `d89b8fc25`, using the expanded fixture on both revisions. On serial Linux x86-64 with Rust 1.99.0 and Node 24.21.0, all 84 distinct Rust tests passed with none failed or ignored. The `control_flow` filter selected 17 JS tests, `numeric_proofs` selected 17 JS and 41 other tests, and `choices` selected 6 JS and 3 other tests.

All nine selected HTML cases passed individually on both revisions. Captured JS harnesses and events matched byte for byte. In `match_relational_guard`, a false guard resumed at the next arm and the function retained one return block. The six results were `small and enabled|small and enabled|small|zero|negative|other`. Literal, structured and short-circuit controls stayed structured.

Cloud thread `6b33c423-df4c-83eb-91b4-dce680585059`, `tmp/validation/js-control/evidence.txt`: formatting and diff checks passed. This establishes focused equivalence only. The combined validation gate remains pending.

### AUD-0030-F02: Fallible indented emission pairs `indent` by hand, and only the dispatcher unwinds it on error

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction - the `emitter.rs:192-217` entry wrapper contains no `?`, so it is a hand-paired but non-fallible block; there are five `JsEmitter::new` call sites, not four. The core claim (non-returning `with_indent`, dead error-path unwinding in the consuming dispatcher) holds.

#### Evidence

- `src/backends/js/output.rs:29-36`: `with_indent` takes a non-returning `FnMut(&mut Self)`, so any block containing `?` cannot use it.
- Fallible blocks therefore pair `self.indent += 1` and `self.indent -= 1` by hand, with `?` in between:
  - `js_function.rs:48-66` (an early `?` at 50-54 and 63 skips the decrement)
  - `js_function.rs:327-334`, `403-413`, `457-459` and `572-581`
  - `js_statement.rs:456-460`, `551-562` and `1142-1151`
- `emitter.rs:192-217` (four nested levels) also pairs `indent` by hand, although that block contains no `?` and could already use the current `with_indent`.
- `src/backends/js/js_statement.rs:1046-1068` is the only place that restores indentation on error (`self.indent -= 2` and `-= 3` before returning). It uses explicit `match` and `if let Err` blocks instead of `?`.
- The restoration has no effect. `lower_module(mut self)` (`emitter.rs:126`) consumes the emitter, and every error discards it. None of the five `JsEmitter::new` call sites (`emitter.rs:41`, `tests/{support,symbols,emission_policy,number_runtime}.rs`) reuses an emitter after an error.

#### Counter-explanation tested

The unwinding might keep test-constructed emitters balanced. No test inspects indentation after a dispatcher error (grep for `emit_dispatcher_for_function` and `.indent` in tests found none). Every other `?` site leaves indentation unbalanced on error anyway, so the dispatcher's care gives no guarantee.

#### Violated contract or cost

Style guide > `Readable Rust style` and `Avoid clever Rust`: control flow should read as named steps without bookkeeping the reader must check. Cost: about 25 lines of error-path arithmetic in the dispatcher that a maintainer has to keep in sync with the nesting depth, an inconsistent pattern across files, and a helper (`with_indent`) that cannot be used in exactly the places that need it.

#### Root owner

`with_indent` in `src/backends/js/output.rs`, and the dispatcher in `src/backends/js/js_statement.rs`.

#### Suggested correction

Non-authorising. Make `with_indent` generic over the closure result (`FnOnce(&mut Self) -> R`, returning `R`) so fallible bodies can use it with `?`. Replace the hand pairs, and delete the error-path unwinding in `emit_dispatcher_for_function` so it uses plain `?`. If balanced indentation after an error ever becomes a real requirement, a guard owned by `with_indent` is the single place to provide it.

#### Fix scope and preserved invariants

Byte-identical successful output. Error values unchanged.

#### Required validation

JS backend unit tests and the pretty-printed JS golden cases.

#### Linked findings

None.

### AUD-0030-F03: `lower_module` inlines the entry-invocation emitter and re-implements the checked function-name lookup

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `lower_module` inlines the 50-line start invocation and repeats the `function_name_by_id` lookup with its own message instead of the checked `function_name` in `lookups.rs:19-32`.

#### Evidence

- `src/backends/js/emitter.rs:126-229`: the module pass mixes its named steps (validate the selection, build symbols, select functions, scan demand, write the prelude, emit functions, write helpers) with a 50-line inline block at 172-221. That block emits the auto-start invocation, including a four-level hand-indented IIFE wrapper for the fallible entry ABI.
- `emitter.rs:176-184` looks up the start function's JS name with `function_name_by_id.get(..).cloned()` and its own `InfrastructureFailure` message. That duplicates the checked lookup `JsEmitter::function_name` (`lookups.rs:19-32`), which every other caller uses.
- The demand-merging loop at `emitter.rs:142-151` (float-to-string casts that add formatter and trap demand) is also inline in the pass instead of belonging to the cast or numeric demand steps it extends.

#### Counter-explanation tested

The block runs only once, and extracting a single-use helper is sometimes just noise. The style guide, however, explicitly prefers a single-use helper when it "names a meaningful operation or isolates a responsibility". The entry invocation is a distinct output contract, covering the fallible entry ABI, `__moth_record_entry_failure` and the process exit code. The guide also requires the main pass function to read as a sequence of named steps. The duplicated lookup has no justification: `function_name` returns `&str` with the same failure lane.

#### Violated contract or cost

Style guide > `Readable Rust style`: "The main function for a module or pass should also read as a sequence of named steps". A reader of `lower_module` has to skip past the JS text of the entry wrapper to find the pass structure. Two missing-symbol messages exist for one invariant.

#### Root owner

`lower_module` in `src/backends/js/emitter.rs`.

#### Suggested correction

Non-authorising. Extract `emit_start_invocation(start_is_fallible)` using `self.function_name(start_function)?`. Move the float-cast demand merge into `collect_used_cast_policies` or a named `require_cast_numeric_helpers` step.

#### Fix scope and preserved invariants

Byte-identical output, the same prelude demand and the same failure lane.

#### Required validation

`src/backends/js/tests/{emission_policy,results,prelude}.rs` and the HTML entry failure cases.

#### Linked findings

AUD-0030-F02 (the inline wrapper is one of the hand-indented blocks).

### AUD-0030-F04: The fixed-collection capacity literal goes through a four-step conversion with three identical failure arms

- State: `closed`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - after `i32::try_from` succeeds, `FixedScalarValue::signed(I32, ..)` (`crates/moth-lexical/src/numeric/fixed_scalar.rs:164`) and `fixed_literal` for an exact I32 carrier cannot fail, so two of the three identical error arms are unreachable.

#### Evidence

`src/backends/js/js_expr.rs:113-139` converts `usize` → `i32::try_from` → `i64::from` → `FixedScalarValue::signed(I32, ..)` → `JsNumericCarrier::fixed_literal`. It builds three separate `InfrastructureFailure::internal` values with the identical message "JS fixed collection capacity exceeds the I32 capacity carrier".

Only the first step can fail. After a successful `i32` conversion, `FixedScalarValue::signed(FixedScalar::I32, i64::from(i32))` is always in range. `fixed_literal` for a signed `I32` value always yields a literal (`numeric_carrier.rs:92-99`). The second and third arms are therefore unreachable, yet they read as real failure sites.

#### Counter-explanation tested

Routing through `fixed_literal` keeps one owner for the I32 literal format, as the comment at lines 114-115 says. That reason holds, and the suggestion keeps it. What it does not justify is three error constructions with the same text, two of them for states that cannot occur. The style guide also asks for a locally evident reason when assuming an invariant.

#### Violated contract or cost

Style guide > `Readable Rust style` (dense conversion chains) and `No user-input panics` (invariant-backed assumptions need a local reason). A reviewer has to check three error sites to see that only one is real, and the repeated message prevents telling them apart if one ever fires.

#### Root owner

The `Collection` arm of `lower_expr` in `src/backends/js/js_expr.rs`.

#### Suggested correction

Non-authorising. Name the step, for example `fixed_capacity_literal(capacity) -> Result<String, InfrastructureFailure>`. Keep the single fallible `i32::try_from` as the infrastructure failure, and treat the two downstream steps as a stated invariant (`compiler_bug!` with a short reason, or an `expect` justified in a comment).

#### Fix scope and preserved invariants

Same literal text, and the same failure for capacities above `i32::MAX`.

#### Required validation

The fixed-collection cases in `src/backends/js/tests/expressions.rs` and `tests/cases/`.

#### Linked findings

None.

#### Resolution 2026-12-03

The capacity conversion reports the existing infrastructure failure above i32::MAX and formats valid capacities through the canonical I32 carrier. The fixed and empty wrapper tests and exact CLI cases passed. The folded view cast still uses the original items array.

## Checked and clean

- `mod.rs`: maps every child module, keeps visibility narrow (`pub(crate)` except the public lowering API) and puts each config constructor's purpose in its WHAT/WHY doc. `JsFunctionEmissionPolicy` is an enum, not a boolean.
- `reachability.rs`: small single-purpose functions with one stated invariant each. The generic `collect_sorted_blocks` closure parameter is justified by its two callers.
- `js_statement.rs` statement dispatch (`emit_statement`) is grouped by meaning with intent comments. `NumericDelivery` and `PreparedInvoke` are meaningful enums replacing a positional boolean and an implicit temp, as the style guide asks.
- `lower_numeric_operation` returns `(String, bool)`. A named result would be marginally clearer, but its two callers immediately branch on the flag and the doc names it, so it was not filed.
- `js_calls.rs`: `LoweredCallTarget` is a meaningful enum, and `substitute_inline_expression` is an explicit loop with exact failure text.
- `js_function.rs` structured emitters: the shape mirrors the HIR terminators and is cohesive. The `BranchTermination` ↔ `Option<BlockId>` conversions repeated at 585-586, 664-667, 744-745, 752-753 and 697-702 were considered and not filed as separate churn, because they fall away under F01's typed result.
- `js_expr.rs`: each operator family (binary, option equality, unary chain, map literal, variant construction) has a named helper. `lower_unary_op` is an explicit loop that avoids recursion.
- `symbols.rs` and `identifiers.rs` naming is descriptive. Dead branches there are covered by AUD-0029-F02.
- `lookups.rs` and `output.rs`: tiny focused owners with module-level exclusion notes.
- Failure lanes elsewhere: `compiler_bug!` is used for HIR-validated invariants (match arity, map arity, Uninitialized terminators and return-slot shape), and `InfrastructureFailure` for missing build-owned symbols and maps. Both are consistent with the style guide.

## Limitations

- Static inspection only. No `cargo clippy`, `rustfmt` or test run.
- `runtime/**`, `package_bindings/**`, `numeric_carrier.rs` and `tests/**` are excluded by assignment.
- `RouteConstruct` lowering (Wire/Route) was excluded under the syntax-migration exclusion.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited location in `js_function.rs`, `js_statement.rs`, `emitter.rs`, `output.rs`, `lookups.rs`, `js_expr.rs` and `numeric_carrier.rs`, plus `FixedScalarValue::signed` in `crates/moth-lexical`; grepped `src/backends/js/tests` for emitter construction and indentation use; checked bug reports, open findings and active plans for overlap.
- Result: 3 confirmed (F01, F03, F04), 1 confirmed with correction (F02), 0 rejected.
- Limitation: static verification only. No builds, clippy or tests were run.
