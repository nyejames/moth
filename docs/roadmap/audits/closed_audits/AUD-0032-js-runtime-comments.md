# AUD-0032: JS runtime helper comments

- State: `complete`
- Kind: `Comments`
- Area: `backends.js.runtime` - JS runtime helper generation and package bindings: `src/backends/js/runtime/**`, `src/backends/js/package_bindings/**` and `src/backends/js/numeric_carrier.rs`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Comment claims were checked against the emitters and their callers by reading, not by generating JS.

## What was inspected

Audited in full (Rust doc comments, inline comments and comments inside emitted JS sources):

- `src/backends/js/runtime/mod.rs`, `aliasing.rs`, `bindings.rs`, `casts.rs`, `choices.rs`, `cloning.rs`, `collections.rs`, `errors.rs`, `maps.rs`, `numeric.rs`, `places.rs`, `strings.rs`, `float_power.js`
- `src/backends/js/package_bindings/mod.rs`, `core/mod.rs`, `core/io.rs`, `core/io_input.js`, `core/random.rs`, `core/text.rs`, `core/time.rs`
- `src/backends/js/numeric_carrier.rs`

Read as context to verify non-local claims (not audited):

- `src/backends/js/emitter.rs` (`lower_module` emission order, demand scans), `js_statement.rs`, `js_function.rs`, `js_expr.rs`, `value_use.rs`, `output.rs`
- `src/first_party_js/mod.rs`, `src/compiler_frontend/builtins/casts/evidence.rs`, `src/compiler_frontend/external_packages/ids.rs`
- `src/backends/wasm/emit/float_power.rs` (existence only, for the `float_power.js` header claim)
- `src/backends/js/tests/prelude.rs`

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (`Comments as reading landmarks`)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Exact numeric identities and physical representation`, `Target-contract validation`, `Backend-facing compiler handoff` and `Numeric scalar storage and carriers`
- `docs/docs/progress/@entry.moth` `Error` row (line 705)

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for this area. AUD-0024 (numeric-proofs comments) excluded the JS numeric carrier and runtime kernels.
- `docs/roadmap/open-audit-findings.md`: AUD-0029 and AUD-0030 cover `backends.js.lowering`. AUD-0031 is the paired Redundancy run on this area.
- `docs/roadmap/completed_audits_log.md`, closed reports and `docs/bug-reports.md`: no entries for this area.
- No active plan targets the JS runtime prelude.

## Findings

### AUD-0032-F01: The runtime module map misplaces the choice group and misstates which helpers set top-level constants

- State: `closed`
- Resolution: The runtime map and prelude comments identify which groups initialise constants and which helpers are emitted after user functions.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `mod.rs:9-10` and the group table list choice helpers as a prelude group although `emitter.rs:164-166` emits them after user functions on demand, and `numeric.rs:937` emits a top-level `const __moth_binary_float_view` that the module and `emit_runtime_prelude` docs omit.

#### Evidence

`src/backends/js/runtime/mod.rs` is the entry map for the area, and it makes three claims the code contradicts:

1. Lines 9-10 list "choice" among "the remaining prelude groups". `emit_runtime_prelude`'s group table (`mod.rs:178-193`) lists "choice helpers" as a prelude group. `emit_runtime_prelude` (`mod.rs:197-219`) never emits choice helpers. `emitter.rs:162-166` emits `emit_runtime_choice_helpers` after all user functions and Core package helpers, and only when `used_choice_equality` is set. The assertion helper (`errors.rs:26`) is emitted the same way (`emitter.rs:168-170`) and is absent from the map. So are the Core package helpers emitted after functions (`emitter.rs:162`).
2. Lines 4-5 say "the optional float-power source also initialises constants in the prelude". Lines 195-196 repeat that "Binary-float power also initialises top-level constants". `emit_binary_float_shortest_helper` also emits a top-level `const __moth_binary_float_view` (`numeric.rs:937`) whenever an F16 or F32 formatter is demanded.
3. The group table describes error helpers as normalising file paths (`mod.rs:184`). That helper is dead (AUD-0031-F01).

#### Counter-explanation tested

1. *The table describes runtime groups, not placement.* The function it documents is `emit_runtime_prelude`, and the header heading says "remaining prelude groups". The text claims placement explicitly.
2. *Placement does not matter because JS function declarations hoist.* That holds for the choice, assertion and Core helpers. It is exactly the fact a maintainer needs: post-function emission is safe only for hoisted declarations, while `const` initialisers must stay before the start invocation. With the comment naming only float power, a maintainer moving the formatter group after user functions, alongside the choice group, would not see that `__moth_binary_float_view` must be initialised before the auto-invoked start call.

#### Violated contract or cost

The style guide requires a multi-file module's `mod.rs` to explain file roles and principal data flow accurately and to keep comments aligned when code moves. A reader opening `mod.rs` first gets a wrong map of what the prelude contains and which helpers carry ordering constraints.

#### Root owner

`src/backends/js/runtime/mod.rs` module documentation and the `emit_runtime_prelude` doc comment.

#### Suggested correction

Correct the wording. Split the map into prelude groups and post-function, demand-only helpers (choice equality, assertion, Core package helpers), and state why the split is safe: hoisted declarations. Name both top-level `const` initialisers, the float-power tables and the binary16/binary32 formatter view, as the reason those groups must precede user code and start. Drop the file-path normalisation line when AUD-0031-F01 is resolved.

#### Fix scope and preserved invariants

Comment-only. Verify against `emitter.rs::lower_module` emission order.

#### Required validation

Documentation review. No test change.

#### Linked findings

AUD-0031-F01, AUD-0032-F02.

### AUD-0032-F02: Error-helper comments describe propagation-context helpers that no path uses

- State: `closed`
- Kind: `Comments`
- Resolution: Removed the unused propagation-context helpers and updated the runtime module map and Error progress row. Targeted Rust checks and rendered HTML confirmed the current Error carrier.
- Verification: confirmed (2026-12, independent verifier) - `errors.rs:3-5` and `:38-43` describe hidden-context propagation helpers whose four functions have no callers anywhere outside `errors.rs`.

#### Evidence

- `src/backends/js/runtime/errors.rs:3-5`: "canonical runtime `Error` construction plus hidden context helpers ... while still allowing the backend to preserve source context internally."
- `errors.rs:38-43`: `emit_runtime_error_helpers` "normalises location paths ... and provides hidden context helpers used by backend-generated propagation paths."

The helpers this prose describes (`__moth_error_normalize_file`, `__moth_error_with_location`, `__moth_error_push_trace`, `__moth_error_bubble`) have no callers anywhere in the repository (AUD-0031-F01). No backend-generated propagation path calls them, and every `__moth_make_error` call passes `null` location and trace. The same doc comment says the group is "used by collection and cast lowering" (`errors.rs:38`). Map helpers (`maps.rs:72`), numeric helpers (`numeric.rs:1025-1031`, `:854-860`) and statement lowering (`js_statement.rs:156-160`) also depend on it.

#### Counter-explanation tested

1. *The comment states intended design.* No accepted plan or authority section names JS error-location propagation as pending work. The progress matrix (`@entry.moth:705`) describes the metadata as existing, which repeats the same false claim rather than supporting it (reported as an incidental lead).
2. *Fixing the code makes the comment true.* The paired Redundancy finding recommends deletion. Either way the current text misleads.

#### Violated contract or cost

The comment states a capability the code does not provide. A reader debugging missing error locations in JS output would trust it and look for a broken caller that never existed.

#### Root owner

`src/backends/js/runtime/errors.rs` module and function documentation.

#### Suggested correction

Correct the wording. Describe the group as canonical `Error` record construction, the `__moth_error_result` carrier and message/code accessors shared by runtime helpers and lowering. Remove "hidden context" and "propagation paths" claims together with the helpers.

#### Fix scope and preserved invariants

Comment-only, or folded into the AUD-0031-F01 deletion.

#### Required validation

Documentation review.

#### Linked findings

AUD-0031-F01, AUD-0032-F01.

### AUD-0032-F03: The string-helper header claims general `String` ownership for a console-only formatter

- State: `closed`
- Resolution: The header names the Core IO consumer and explains the nullish and map display rules.
- Kind: `Comments`
- Verification: confirmed with correction - the `__moth_value_to_string` caller is `IO_WRITE_JS` at `package_bindings/core/io.rs:16`, not line 113; the overclaiming header and missing consumer are as described.

#### Evidence

`src/backends/js/runtime/strings.rs:3-5`: "WHAT: canonical runtime handling for Moth `String` values and value-to-string conversion. WHY: generic output formatting has a distinct contract from typed String operations and must preserve the existing nullish and map-display behavior."

The module emits one helper, `__moth_value_to_string` (`strings.rs:11-28`). Its only caller in the repository is `__moth_io_write` in `@core/io` (`IO_WRITE_JS`, `package_bindings/core/io.rs:16`). Typed `String` casts live in `casts.rs` (`__moth_cast_*_to_string`), and template and string operations are lowered elsewhere. `emit_runtime_string_helpers` has no doc comment, so the header is the only explanation.

#### Counter-explanation tested

1. *"Canonical" means canonical for generic display.* The second sentence says that, but the first claims ownership of Moth `String` handling generally, which a reader would use to route string work here.
2. *"Preserve the existing nullish and map-display behavior" records a contract.* It names no consumer or rule, so a reader cannot tell why `undefined`/`null` become `""` or why maps print a placeholder. It reads as history rather than intent. The non-local fact is that `@core/io` console writes accept any runtime value, including absent values and maps, and must not print JS object text.

#### Violated contract or cost

The style guide forbids comments that claim ownership of work performed elsewhere and asks comments to name the consumer whose contract they protect. The overclaim invites new typed string helpers into the wrong module. The missing consumer hides that the helper is a Core IO dependency emitted unconditionally.

#### Root owner

`src/backends/js/runtime/strings.rs` module documentation.

#### Suggested correction

Correct the wording. State that the module owns generic display conversion for `@core/io` console output, name `__moth_io_write` as the consumer, and give the reasons for the nullish and map branches.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Documentation review.

#### Linked findings

None.

### AUD-0032-F04: The fast integer wrap comment refers to a multiply helper that does not exist

- State: `closed`
- Resolution: The wrapping comment records why fast multiplication supplies the low bits with `Math.imul`.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - no fast multiply helper exists; fast multiply is inline `__moth_fast_int_wrap(Math.imul(..))` at `numeric_carrier.rs:941`, so the `numeric.rs:577-579` comment points at a non-existent helper.

#### Evidence

`src/backends/js/runtime/numeric.rs:577-579`, on `emit_fast_number_integer_wrap_helper`: "WHY: a Number multiply loses product low bits above 2^53, so the multiply helper must narrow an exact 32-bit product."

No fast multiply helper exists. Fast Number multiplication is rendered inline as `__moth_fast_int_wrap(Math.imul(left, right), bits, signed)` (`numeric_carrier.rs:941`). The non-local invariant is that `__moth_fast_int_wrap` is exact only when its input already holds the exact low 32 bits, so the multiply lowering must use `Math.imul`, never `*`. That invariant lives in another file, and the comment does not state it.

#### Counter-explanation tested

1. *"Multiply helper" loosely means the multiply expression.* The surrounding helpers are literal `__moth_fast_int_*` functions, so a reader will search for `__moth_fast_int_mul` and find nothing. The constraint on the caller is still unstated.
2. *The `Math.imul` comment on the power helper (`numeric.rs:634-636`) covers it.* That comment explains the power helper's own accumulator, not the inline multiply lowering in `numeric_carrier.rs`.

#### Violated contract or cost

A maintainer changing the fast multiply rendering to `left * right` would get silently wrong low bits for 32-bit products above 2^53. The comment that should warn them points at a non-existent helper.

#### Root owner

`src/backends/js/runtime/numeric.rs`, `emit_fast_number_integer_wrap_helper` doc comment. Optionally add a one-line reciprocal note at the `Math.imul` arm in `numeric_carrier.rs`.

#### Suggested correction

Correct the wording. Say that the wrap helper is exact for inputs whose low 32 bits are exact: add, subtract and negate results within 2^53, and `Math.imul` products. Say that fast multiply lowering must therefore pass a `Math.imul` product.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Documentation review.

#### Linked findings

None.

### AUD-0032-F05: Binary-float negation comment narrates its refactor history

- State: `closed`
- Resolution: The negation comment retains the shared rounding and signed-zero invariant.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the `numeric_carrier.rs:1052-1054` clause "only its delivery differed before this owner" records history, not a current constraint; low impact.

#### Evidence

`src/backends/js/numeric_carrier.rs:1052-1054`, on `binary_float_negate_expression`: "...negation is the one binary float operation with no failure edge, and only its delivery differed before this owner."

"Before this owner" describes a past state, two separate negation renderings that were later merged, and no current constraint. The first half of the sentence, both deliveries sharing one expression so rounding and signed zero agree, already carries the intent.

#### Counter-explanation tested

The clause could warn against re-splitting the paths. The preceding sentence already gives that reason in present terms, so the clause adds only history.

#### Violated contract or cost

The comments checklist and style guide treat implementation history recorded by Git as noise. Low impact.

#### Root owner

`src/backends/js/numeric_carrier.rs`.

#### Suggested correction

Delete the noise: drop the "and only its delivery differed before this owner" clause.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Documentation review.

#### Linked findings

None.

## Checked and clean

- **`bindings.rs`, `aliasing.rs`, `places.rs`**: headers and inline comments match the emitted helpers. The cyclic-alias guard comment (`aliasing.rs:26-27`), the projected-alias rooting rationale (`places.rs:3-7`, `:18-22`) and the host/Moth argument normalisation note (`bindings.rs:52-53`, verified against `value_use.rs:37`, `:107-124`) state real non-local constraints.
- **`cloning.rs`**: the single-memo explanation is accurate.
- **`choices.rs`**: the frontend-approval assumption is stated where it justifies `===` on primitive payloads. Placement is described correctly in this file. The mismatch is only in `mod.rs` (F01).
- **`collections.rs`**: the representation and semantic policy list matches every helper body, including the strict fixed-push wrapper check and error codes. The I32 Number-carrier rationale is accurate.
- **`maps.rs`**: the header policy and per-helper landmark comments match the bodies.
- **`casts.rs`**: sparse comments, but most helpers are self-describing. The HashSet ordering comment (`casts.rs:91-92`) is accurate. It does not say why Dec conversions need a separate pass (`numeric_scalars()` excludes `Dec`). That gap is left to AUD-0031-F04, whose fix removes the separate pass.
- **`numeric.rs`**: the module header, `NumericHelperDelivery`, Dec kernel and fallible family, integer family, fast division, remainder and power, float family, validator and formatter comments match the code. `emit_runtime_numeric_helpers`'s note on the shared `emitted` set is accurate.
- **`NumericRuntimeHelperUsage`** (`mod.rs:41-109`): the demand rationale and per-field notes are accurate. `uses_float_power` explains the pow member pairing.
- **`numeric_carrier.rs`**: carrier, conversion, fast store, fast operation, scalar, proven and checked lowering docs are accurate against their code, including the classifier order and the proof-lookup laziness claim.
- **`package_bindings`**: module roots, the `CoreJsHelper` inventory note, the IO ordering note (`io.rs:115`), the browser-console `print`/`line` rationale, the `io_input.js` placeholder explanation and the time helpers' grammar and range rationale are accurate. `io_input.js` inline comments explain the publication boundary, key identity, auto-repeat and focus-loss handling.
- **`float_power.js`**: the header names the fdlibm origin, licence notice and the Wasm counterpart (`src/backends/wasm/emit/float_power.rs`). The body has no landmarks, but it is a faithful port whose structure follows the referenced algorithm, so this was not filed.

## Limitations

- Static inspection only. Emission order claims were verified by reading `emitter.rs`, not by generating output.
- Comments in out-of-area callers (`emitter.rs`, `js_statement.rs` and others) were read only to verify claims and are not covered.
- The incidental progress-matrix inaccuracy (`@entry.moth:705`) is documentation, not this kind, and is reported to the coordinator as a lead.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited comment and the code it describes in `runtime/{mod,errors,strings,numeric}.rs`, `numeric_carrier.rs`, `package_bindings/core/io.rs` and `emitter.rs::lower_module`; grepped the repository for `__moth_value_to_string`, the error-context helpers and any fast multiply helper; checked bug reports, open findings and active plans.
- Result: 4 confirmed (F01, F02, F04, F05), 1 confirmed with correction (F03: caller line number), 0 rejected.
- Additional correction not tied to a finding: the IO ordering note cited under `Checked and clean` as `io.rs:115` is at `core/io.rs:18`.
- Limitation: static verification only. No builds, tests or generated-JS inspection were run.
