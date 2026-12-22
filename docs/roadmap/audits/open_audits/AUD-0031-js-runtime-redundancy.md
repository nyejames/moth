# AUD-0031: JS runtime helper redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `backends.js.runtime` - JS runtime helper generation and package bindings: `src/backends/js/runtime/**`, `src/backends/js/package_bindings/**` and `src/backends/js/numeric_carrier.rs`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Repository history before `c4621818` is squashed, so the origin of dead helpers could not be traced to a specific removal commit. Generated-output effects were inferred by reading the emitters, not by running the JS backend.

## What was inspected

Audited in full:

- `src/backends/js/runtime/mod.rs`, `aliasing.rs`, `bindings.rs`, `casts.rs`, `choices.rs`, `cloning.rs`, `collections.rs`, `errors.rs`, `maps.rs`, `numeric.rs`, `places.rs`, `strings.rs`, `float_power.js`
- `src/backends/js/package_bindings/mod.rs`, `core/mod.rs`, `core/io.rs`, `core/io_input.js`, `core/random.rs`, `core/text.rs`, `core/time.rs`
- `src/backends/js/numeric_carrier.rs`

Read as caller and consumer evidence only (not audited):

- `src/backends/js/emitter.rs` (`lower_module`, prelude and post-function helper emission, demand scans)
- `src/backends/js/js_statement.rs` (error-carrier and binding-helper call sites), `js_function.rs`, `js_expr.rs`, `value_use.rs`, `output.rs`, `mod.rs`
- `src/first_party_js/mod.rs` (helper inventory consumer)
- `src/compiler_frontend/builtins/casts/evidence.rs` (`numeric_scalars`), `src/compiler_frontend/external_packages/ids.rs`
- `src/projects/html_project/js_path.rs`, `src/projects/dev_server/dev_client.rs` (host readers of `__moth_location`)
- `src/backends/js/tests/prelude.rs`, test hits from repository-wide greps for each helper name

Repository-wide greps (`src`, `crates`, `xtask`, `tests`, `docs`) were run for every `__moth_*` helper named in a finding.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Exact numeric identities and physical representation`, `Target-contract validation`, `Backend-facing compiler handoff` and `Numeric scalar storage and carriers`
- `docs/docs/progress/@entry.moth` rows for `Error` (line 705)

Memory documentation was not routed: no finding touches copies, handles or ownership.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for this area. `projects.html_runtime_glue` (AUD-0026) covers HTML runtime glue and is excluded. `analysis.numeric_proofs` (AUD-0022) explicitly excluded the JS numeric carrier and runtime kernels.
- `docs/roadmap/open-audit-findings.md`: AUD-0029 and AUD-0030 cover the adjacent `backends.js.lowering` area. No overlap was filed here for the lowering files.
- `docs/roadmap/completed_audits_log.md` and closed reports: no prior coverage of this area.
- `docs/bug-reports.md`: no entry for the JS runtime prelude, error helpers or package bindings.
- No active plan under `docs/roadmap/plans/` targets the JS runtime prelude. The sweep's global exclusions (const execution, borrow checker, syntax migration) do not touch this area.

## Findings

### AUD-0031-F01: Error location and trace helpers are emitted in every prelude but have no callers

- State: `closed`
- Kind: `Redundancy`
- Resolution: Removed the unused typed Error location and trace helpers, fields and hook argument. The typed hook still carries the exact message and unsigned code. Unexpected startup faults retain available source information. Debug and release rendered probes and a live development report verified both paths.
- Verification: confirmed (2026-12, independent verifier) - a repository-wide grep (excluding audit reports) finds the four helper names only in `errors.rs`, every `__moth_make_error` caller passes `null, null`, and no active plan reinstates error-location propagation.

#### Evidence

`emit_runtime_error_helpers` (`src/backends/js/runtime/errors.rs:44`) unconditionally emits four helpers that nothing calls:

- `__moth_error_normalize_file` (`errors.rs:51-71`), called only by `__moth_error_bubble`
- `__moth_error_with_location` (`errors.rs:118-125`), called only by `__moth_error_bubble`
- `__moth_error_push_trace` (`errors.rs:127-135`), called only by `__moth_error_bubble`
- `__moth_error_bubble` (`errors.rs:137-154`), called by nothing

A repository-wide grep across `src`, `crates`, `xtask`, `tests` and `docs` finds these four names only in `errors.rs`. No lowering file emits a call, no host glue calls them, and no test asserts their presence (`src/backends/js/tests/prelude.rs:145-154` checks only `__moth_make_error`).

Because `__moth_error_bubble` is the only writer of non-null location and trace values, every remaining `__moth_make_error` call passes `null, null` (`errors.rs:90`, `casts.rs:854`, `casts.rs:888`, `casts.rs:915`, `casts.rs:936`). The `location` and `trace` parameters of `__moth_make_error` and the `__moth_trace` field are therefore always null in generated code. `emit_runtime_prelude` calls this group unconditionally (`runtime/mod.rs:206`), so every JS output carries about 40 lines of dead helper source.

#### Counter-explanation tested

1. *Hosts read the metadata.* `src/backends/js/emitter.rs:203` and `src/projects/html_project/js_path.rs:568` read `moth_error.__moth_location` for entry-failure reporting, and `src/projects/dev_server/dev_client.rs:143` reads it for display. They read only the field and never call any of the four helpers, and no generated path ever sets the field to a non-null value. The host readers keep the field shape alive but not the helpers.
2. *The progress matrix promises it.* `docs/docs/progress/@entry.moth:705` says "Hidden location/trace metadata remains backend-internal." That describes a feature the JS output does not produce. It is a documentation inaccuracy, not a caller (reported as an incidental lead).
3. *Indirect invocation.* Searches for string-built names (`"__moth_error_" +`, `globalThis.__moth_error`) and runtime-module sources found none. The helpers are plain function declarations with no registry.

#### Violated contract or cost

`AGENTS.md` (`Rules before writing a patch`) requires removing dead code and stale helpers. The helpers add emitted output to every program and give maintainers a false picture that runtime errors carry propagation traces, which the progress matrix has already absorbed.

#### Root owner

`src/backends/js/runtime/errors.rs`, `JsEmitter::emit_runtime_error_helpers`.

#### Suggested correction

Delete the four helpers. Then decide whether `__moth_make_error` keeps its `location` and `trace` parameters and fields. Removing them is the smaller design unless an accepted plan reinstates error-location propagation. The `__moth_location` field read by entry-failure hosts and the dev client is a cross-owner contract, so either keep it as an always-null field or remove those readers in the same change. Correct the `Error` progress row in the same change.

#### Fix scope and preserved invariants

Preserve `__moth_make_error`, `__moth_error_result`, `__moth_error_message` and `__moth_error_code`, the lowered `Error.message`/`Error.code` field names and the entry-failure host call shape. If the location field is removed, the host readers in `emitter.rs`, `js_path.rs` and `dev_client.rs` and their tests (`js_path_tests.rs:632`, `:669`, `host.rs:261`, `dev_client_tests.rs:150`, `:198`) change together.

#### Required validation

JS backend unit tests (`src/backends/js/tests/`), HTML project JS path tests, dev-client tests and the HTML-JS integration cases that cover fallible entry functions.

#### Linked findings

AUD-0032-F02 (stale comments describing these helpers).

### AUD-0031-F02: Builtin error-carrier source is formatted in four places in the runtime

- State: `closed`
- Kind: `Redundancy`
- Resolution: Shared the existing carrier formatter across equivalent built-in failure paths. The separate fast trap, dynamic messages and foreign ABI paths retain their own contracts. Focused Rust tests and rendered numeric, map and cast controls passed.
- Verification: confirmed with correction - the existing `error_result_source` use in `core/io.rs` is at line 58, not 155; the duplicate renderings in `numeric.rs:1025-1031`, `maps.rs` (five sites) and the three `casts.rs` cast helpers are as described.

#### Evidence

`error_result_source` (`src/backends/js/runtime/errors.rs:16-22`) is the documented owner. Its comment says it exists so generated helper sources take `Error.code` from `BuiltinErrorCode`. It renders `__moth_error_result("<default_message>", <code>)`. The same rendering is reimplemented inside this area:

- `numeric.rs:1025-1031`: private `JsEmitter::error_result_call`, which does not use `self`, renders `return __moth_error_result("<message>", <code>);`. It is used by `emit_number_fallible_helpers`, `emit_integer_helpers`, `emit_float_helpers` and `emit_float_validate_helper`.
- `maps.rs:23-29`, `:72`, `:79`, `:102`, `:119`, `:126`: five inline `format!` calls build the same `__moth_error_result("{message}", {code})` text from hand-split `as_u32().to_string()` and `default_message()` locals.
- `casts.rs:878-889`, `:902-916`, `:926-937`: `__moth_cast_int_to_char`, `__moth_cast_string_to_bool` and `__moth_cast_string_to_char` emit `{ tag: "err", value: __moth_make_error("<message>", <code>, null, null) }`. That is the body of `__moth_error_result` (`errors.rs:87-93`) expanded inline.

Outside the area, `js_statement.rs:156-160` and `:819-823` format the same call a fifth and sixth way with `{:?}` quoting. That differs from the `"\"{}\""` quoting used inside the area.

`collections.rs:47-51`, `core/io.rs:58` and `core/time.rs:27-28`, `:90` already use `error_result_source`. So the owner exists and is used beside the copies.

#### Counter-explanation tested

1. *Different output shapes.* `error_result_call` adds `return ` and `;`. The cast sites build the carrier object inline. Both are trivial wrappers around the same text, and the generated JS is behaviourally identical: `__moth_error_result(m, c)` returns exactly `{ tag: "err", value: __moth_make_error(m, c, null, null) }`.
2. *Messages differ per site.* All copies use `BuiltinErrorCode::default_message()` and `as_u32()`. The cast helpers that build dynamic messages (`message` variables at `casts.rs:206` and similar) are a different shape and are not counted here.
3. *Quoting.* No current `default_message()` contains `"` or `\`, so the two quoting styles agree today. They would diverge silently if a message gained either character, which is the drift cost.

#### Violated contract or cost

The style guide's `Returning errors` section says to centralise repeated diagnostic construction. `AGENTS.md` asks for one owner per rule. Changing the carrier helper name, the message escaping or the code source now needs edits in four runtime files plus the lowering. The cast copies also bypass `__moth_error_result`, so a change to its body would not reach them.

#### Root owner

`src/backends/js/runtime/errors.rs`, `error_result_source`.

#### Suggested correction

Consolidate locally. Route `maps.rs`, `numeric.rs` (delete `error_result_call`) and the three `casts.rs` sites through `error_result_source`, and have the cast helpers return `__moth_error_result(...)`. Choose one escaping rule (the `{:?}` form, or a JS string-literal encoder) inside `error_result_source`. The out-of-area `js_statement.rs` copies belong to the `backends.js.lowering` owner and can adopt the same function.

#### Fix scope and preserved invariants

Error codes, default messages and carrier shape stay unchanged. Generated text changes only where the cast helpers stop inlining the carrier. Check golden or substring assertions over those helpers.

#### Required validation

JS runtime helper tests (`runtime_helpers.rs`, `number_runtime.rs`, `uint_runtime.rs`, `fast_numeric_runtime.rs`), cast and map integration cases.

#### Linked findings

None.

### AUD-0031-F03: `NumericRuntimeHelperUsage::any` duplicates the per-field emission gates and already omits six fields

- State: `closed`
- Resolution: Removed the outer aggregate guard. Each numeric helper keeps its individual demand gate and shares cast helper de-duplication as before.
- Remediation verification: Passed 232 JS backend and 3 first-party inventory Rust tests, five exact HTML CLI cases and four byte-identical release output comparisons.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `any()` has one caller (`runtime/mod.rs:213`), every emission in `emit_runtime_numeric_helpers` is gated on its own field, and the six power flags are absent from `any()` but only ever set together with their `*_ops` flag.

#### Evidence

`NumericRuntimeHelperUsage::any` (`src/backends/js/runtime/mod.rs:143-168`) ORs 24 demand flags. Its only caller is `emit_runtime_prelude` (`mod.rs:213`), which uses it to skip `emit_runtime_numeric_helpers`. That function (`numeric.rs:47-180`) already gates every emission on its own field, and it has no side effect when every flag is false. The `emitted` set is touched only inside the gated `emit_bigint_to_binary_float_helper`.

`any()` does not list `binary16_power`, `binary32_power`, `binary64_power`, `fast_binary16_power`, `fast_binary32_power` or `fast_binary64_power` (`mod.rs:67-69`, `:98-100`). Yet `emit_runtime_numeric_helpers` gates the shared `float_power.js` emission on them through `uses_float_power` (`numeric.rs:55-58`). The omission is harmless today only because every producer sets a power flag together with its `*_ops` flag (`numeric_carrier.rs:1380-1410`, `:1485-1511`).

#### Counter-explanation tested

1. *Short-circuit for speed.* The skipped work is about 30 boolean tests per module. No measurement is claimed, and the guard is not needed for correctness.
2. *Readability.* `any()` could be read as "this module uses numeric code". It has no other consumer, and the per-field gates already express that.

#### Violated contract or cost

This is a second hand-maintained list of the same demand fields, and it has already drifted. A new demand flag set without an accompanying `*_ops` flag would silently drop its helper whenever it is the module's only numeric demand, leaving a dangling call in generated JS.

#### Root owner

`src/backends/js/runtime/mod.rs`, `NumericRuntimeHelperUsage`.

#### Suggested correction

Delete `any()` and call `emit_runtime_numeric_helpers` unconditionally from `emit_runtime_prelude`.

#### Fix scope and preserved invariants

Emitted output is unchanged for every current demand combination. Demand-driven omission (`tests/number_runtime.rs`, `prelude.rs:223`) must still hold.

#### Required validation

JS backend tests covering numeric helper omission and emission.

#### Linked findings

None.

### AUD-0031-F04: Dec cast helper emission re-derives `JsNumericConversion::required_helpers`

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `numeric_scalars()` excludes Dec so Dec conversions bypass `emit_numeric_conversion_helpers`, and `casts.rs:70-101` hand-reproduces `required_helpers` for the two `CheckedNumber*` variants.

#### Evidence

`JsNumericConversion::required_helpers` (`src/backends/js/numeric_carrier.rs:500-522`) is the declared single owner of the helpers a conversion needs ("lowering must never reference a helper that the runtime prelude did not select, so the call and its helper requirements are decided in one place", `numeric_carrier.rs:192-193`). For `CheckedNumberScaleNarrow` it returns `[FormatNumber, CastNumberScale]`, and for `CheckedNumberToInteger` it returns `[FormatNumber, CastNumberToInteger]`.

`emit_runtime_cast_helpers` (`src/backends/js/runtime/casts.rs:23-147`) routes fixed-width conversions through `emit_numeric_conversion_helpers`, which consumes `required_helpers` (`casts.rs:47-58`, `:149-186`). Dec (`Number`) conversions never reach that loop because `numeric_scalars()` excludes `Dec` (`compiler_frontend/builtins/casts/evidence.rs:188-193`). Instead `casts.rs:70-101` reclassifies every Dec policy, matches the same two variants into two booleans and hand-emits `emit_format_number_helper`, `emit_cast_number_scale` and `emit_cast_number_to_integer`. That reproduces `required_helpers` for those two variants.

#### Counter-explanation tested

1. *Deterministic order.* The comment at `casts.rs:91-92` says the booleans exist because `used_cast_policies` is a `HashSet`. Determinism does not need a second helper table. Collecting the classified Dec conversions (or their `required_helpers` union) into an ordered collection and calling `emit_numeric_conversion_helpers` gives the same stable order, and `required_helpers` is already dependency-first.
2. *Different helpers.* The hand-written branch emits exactly the members `required_helpers` lists, in the same order. Other Dec variants (`IntegerToNumber`, `NumberScaleWiden`, `ToBigInt`, `Identity`) need no helper in both paths.

#### Violated contract or cost

Two owners now decide Dec conversion helper demand. Adding a dependency to either `CheckedNumber*` variant in `required_helpers` would update fixed-width emission but not Dec emission. The lowering would then reference a helper the prelude omitted, which is the exact failure the owner's comment guards against.

#### Root owner

`src/backends/js/numeric_carrier.rs`, `JsNumericConversion::required_helpers`. The consumer to change is `emit_runtime_cast_helpers`.

#### Suggested correction

Move the Dec pass onto the owner. Classify each Dec `NumericConversion` policy, sort deterministically and call `emit_numeric_conversion_helpers` for each. Delete the two booleans and the hand-written branch. The `NumericToString(Number)` formatter demand at `casts.rs:103-109` is a separate fact and stays.

#### Fix scope and preserved invariants

Helper emission order must stay deterministic across runs. Generated output for current programs should be byte-identical: `FormatNumber` before the cast helper.

#### Required validation

Dec cast tests in `src/backends/js/tests/` (`number_runtime.rs` and cast-related files) and Dec cast integration cases. Run them twice or with differing hash seeds if available to confirm stable ordering.

#### Linked findings

None.

### AUD-0031-F05: Core package helper emission repeats `emit_referenced_core_helpers` and keeps a parallel `TimeJsHelper` type

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - corrected the line numbers (`core/mod.rs:64-70` and `:33-40`, `core/io.rs:103` and `:54-67`, `core/random.rs:15-24` and `:26-34`); the duplicated loops and the parallel `TimeJsHelper` type are as described.

#### Evidence

`package_bindings/core/mod.rs:64-70` defines `emit_referenced_core_helpers(&[CoreJsHelper])`, which emits each helper whose name is a referenced runtime function. Only `core/io.rs:103` calls it. The other packages reimplement it:

- `core/text.rs:54-60`: `emit_core_text_helpers` is the same loop over `CORE_TEXT_JS_HELPERS`, line for line.
- `core/random.rs:26-34`: two hand-written `if` blocks over the same names and sources as `CORE_RANDOM_JS_HELPERS` (`random.rs:15-24`), in the reverse order of the inventory array.
- `core/time.rs:106-109`, `:131-138`: `TimeJsHelper { name: &'static str, source: String }` duplicates `CoreJsHelper { name, source: &'static str }`. `core_javascript_helpers` converts it back into `CoreJsHelper` with `helper.source.as_str()` (`core/mod.rs:33-40`), and `emit_core_time_helpers` repeats the loop because the slice type differs.

`core/io.rs:54-67` shows the existing pattern that makes `TimeJsHelper` unnecessary. A `LazyLock<String>` produces a `&'static str` that fits `CoreJsHelper` directly.

#### Counter-explanation tested

1. *Time sources are generated.* They interpolate error codes, which is why they are `String`s. `io_input.js` has the same need and still yields a `CoreJsHelper`. A `static LazyLock<[CoreJsHelper; 2]>` built from two `LazyLock<String>` sources, or a `LazyLock` of `CoreJsHelper` values borrowing static strings, removes the second type.
2. *Random order matters.* Emission order only affects output layout. Function declarations are hoisted and no test pins the order (`prelude.rs` asserts presence only).

#### Violated contract or cost

`AGENTS.md` says to reuse existing utilities and avoid parallel structs. Three copies of the demand-gated loop and two helper record types mean a change to referenced-helper policy, such as dependency handling like the `__moth_io_write` special case, must be repeated per package.

#### Root owner

`src/backends/js/package_bindings/core/mod.rs`.

#### Suggested correction

Consolidate locally. Make `emit_core_text_helpers`, `emit_core_random_helpers` and `emit_core_time_helpers` call `emit_referenced_core_helpers` with their inventory slices (or inline those calls into `emit_core_package_helpers`). Replace `TimeJsHelper` with `CoreJsHelper` and drop the conversion in `core_javascript_helpers`.

#### Fix scope and preserved invariants

Demand-driven emission and the first-party inventory (`src/first_party_js/mod.rs:57-62`) must still list every helper. Random helper emission order may change from float-first to inventory order.

#### Required validation

`src/first_party_js/tests.rs`, `src/backends/js/tests/prelude.rs` IO/random/text/time reachability tests and Core package integration cases.

#### Linked findings

None.

### AUD-0031-F06: Parse-failure message construction is repeated across three cast helpers

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `__moth_number_parse_error` (`casts.rs:275-280`) and the `invalidFormat`/`outOfRange` closures in `__moth_cast_int` and `__moth_cast_float` build the identical message text.

#### Evidence

Generated JS builds the same parse-failure carrier, `__moth_error_result("Cannot parse " + targetName + " from " + __moth_debug_string(value), code)`, in three places:

- `casts.rs:275-281`: the named helper `__moth_number_parse_error(value, targetName, code)`, emitted only inside `emit_cast_number`
- `casts.rs:458-463`: two closures, `invalidFormat` and `outOfRange`, inside `__moth_cast_int`
- `casts.rs:492-497`: the same two closures inside `__moth_cast_float`

All three depend on `__moth_debug_string` and differ only in the code argument.

#### Counter-explanation tested

1. *Closures avoid an extra helper when Dec parsing is absent.* A shared parse-error helper would be deduplicated through the existing `emitted` set like `__moth_debug_string`. It costs one small function only when a parse cast is reachable.
2. *Messages differ by type.* `targetName` is a runtime argument in all three, so the text is identical.

#### Violated contract or cost

The parse message wording is a user-visible `Error.message` produced in three places. A wording or escaping change must be made three times and can drift between integer, float and Dec parsing.

#### Root owner

`src/backends/js/runtime/casts.rs`.

#### Suggested correction

Consolidate locally. Emit one deduplicated `__moth_parse_error(value, targetName, code)` helper, demanded by `emit_cast_int`, `emit_cast_float` and `emit_cast_number`, and call it from all three parsers.

#### Fix scope and preserved invariants

Messages, codes and the `__moth_debug_string` rendering stay identical.

#### Required validation

String-to-numeric cast tests and integration cases for invalid-format and out-of-range parses on integer, float and Dec targets.

#### Linked findings

AUD-0031-F02 (same error-construction family, independent fix).

### AUD-0031-F07: Collection and map helper templates keep constant interpolation slots from removed carrier variants

- State: `closed`
- Resolution: Removed constant interpolation slots from the collection and map helper sources. First-party inventory still reads the same collection source.
- Remediation verification: Passed 232 JS backend and 3 first-party inventory Rust tests, five exact HTML CLI cases and four byte-identical release output comparisons.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the five collection locals and the map `length_value` are constant text interpolated into otherwise literal templates; impact is low, as the report states.

#### Evidence

`collection_javascript_helpers` (`src/backends/js/runtime/collections.rs:53-57`) binds five string locals that never vary: `capacity_validation`, `index_validation`, `index_access = "index"`, `capacity_full` and `length_value = "items.length"`. It then interpolates them into otherwise literal sources (`collections.rs:98`, `:108`, `:123`, `:138`, `:159`, `:178`, `:188`). `maps.rs:31-32` does the same with `length_value = "map.map.size"`, used once at `maps.rs:148`. The adjacent comments (`collections.rs:44-45`, `maps.rs:31`) explain that indices and lengths are exactly I32 on the Number carrier, so no alternative spelling exists.

#### Counter-explanation tested

1. *The locals name concepts.* `index_access = "index"` names nothing beyond its own text. The predicate locals are used once each, inside the function they would document. They exist because the sources are `format!` templates, a shape left from when a BigInt carrier variant needed different spellings, as the "no BigInt coercion path" comments in `places.rs:43-44` and `collections.rs:44-45` indicate.
2. *Error interpolation still needs `format!`.* The `error_result_source` values remain genuine interpolations. Only the constant slots are redundant.

#### Violated contract or cost

Readers must resolve indirections to learn that the JS is fixed text, and the slots suggest a carrier parameterisation that no longer exists. This is low impact.

#### Root owner

`src/backends/js/runtime/collections.rs` and `src/backends/js/runtime/maps.rs`.

#### Suggested correction

Inline the constant fragments into the helper sources and keep `format!` only for the error-carrier interpolations.

#### Fix scope and preserved invariants

Generated JS must stay byte-identical. The first-party inventory consumes the same text.

#### Required validation

`src/backends/js/tests/runtime_helpers.rs`, collection and map tests and `src/first_party_js/tests.rs`.

#### Linked findings

None.

## Checked and clean

- **Binding, alias and computed-place helpers** (`bindings.rs`, `aliasing.rs`, `places.rs`): each helper has current callers in `js_statement.rs`, `js_function.rs`, `js_expr.rs` and `value_use.rs`. `__moth_field` and `__moth_index` have identical bodies apart from the key name. They were kept separate because `js_expr.rs:232-236` emits them as distinct operations, tests pin both (`tests/bindings.rs:958-991`) and merging would save only a few emitted lines.
- **Clone and string helpers** (`cloning.rs`, `strings.rs`): the map branch is gated by `emitted_code_uses_maps` in both, which is a real demand distinction. `__moth_value_to_string` is emitted unconditionally though its only caller is `__moth_io_write` (`core/io.rs:113`). This is demand-gating output size, not duplicated ownership, so it is not filed under Redundancy.
- **Choice equality and assertion helpers**: emitted after functions only on demand (`emitter.rs:164-170`). There is no parallel owner.
- **Collection inventory**: `collection_javascript_helpers` is the single source for both emission and `first_party_js` inventory. There is no copy.
- **Map helpers**: each helper is reached by lowering. Fallible versus infallible splits match the documented contract.
- **Numeric runtime families** (`numeric.rs`): checked and fast float families share one generator through `NumericHelperDelivery`. The integer family is parameterised by carrier. Fast Number and BigInt division, remainder and power helpers differ in carrier arithmetic and width handling and are not equivalent. The emitter hard-codes helper suffixes (`add`, `sub` and so on) that `binary_float_helper_operation` and `helper_operation` also spell. That definer/caller name coupling is inherent, and tests reach every member, so it was not filed.
- **`fatal_numeric_trap_throw`**: one owner, reused by fast helpers and lowering.
- **`numeric_carrier.rs`**: `JsNumericCarrier`, `JsNumericConversion`, `JsFastStoreConversion`, `JsFastNumericLowering`, `JsScalarNumericLowering`, `JsProvenIntegerLowering` and `JsCheckedNumericLowering` each own distinct classification and demand facts. `JsNumericConversion::proven_safe_integer_narrowing` and `classify` share carrier-change rules by intent: the proven path omits only the predicate. `require_fast_float_helpers` and the checked float arm of `JsCheckedNumericLowering::require_helpers` are structurally parallel but set disjoint field sets.
- **`io_input.js` demand list** (`core/io.rs:167-183`): `INPUT_HELPER_NAMES` repeats the `ExternalFunctionId::IoInput*` names. It is kept because `prelude.rs:466-499` checks every input function against the shared blob, and the registry offers no package-membership query to replace the list.
- **`float_power.js`**: a single fdlibm port with no duplicate in the JS area. The Wasm backend's separate implementation is target-specific.
- **`package_bindings/mod.rs`**: a thin module root with no logic.

## Limitations

- Static inspection only. No generated JS was produced to confirm byte-level effects. Claims about emitted output were derived from the emitters.
- History before `c4621818` is squashed, so F01 and F07 could not be tied to the commit that removed their callers or variants.
- Caller files outside the area (`js_statement.rs`, `emitter.rs` and others) were read only to establish callers. Duplication located there (the `js_statement.rs` error-carrier copies in F02) is noted for the `backends.js.lowering` owner and not claimed as coverage.
- No performance claim is made for any finding.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited location in `runtime/{errors,mod,numeric,casts,maps,collections,places}.rs`, `package_bindings/core/{mod,io,random,text,time}.rs`, `numeric_carrier.rs`, `compiler_frontend/builtins/casts/evidence.rs` and the lowering-side `js_statement.rs` copies; grepped the whole repository (excluding audit reports) for each `__moth_*` helper and `__moth_location`; checked the `Error` progress row, bug reports, open findings and active plans.
- Result: 5 confirmed (F01, F03, F04, F06, F07), 2 confirmed with correction (F02, F05: line numbers in `package_bindings/core`), 0 rejected.
- Additional correction not tied to a finding: several `core/io.rs` line numbers under `Checked and clean` are also off (the `__moth_value_to_string` caller is `IO_WRITE_JS` at `core/io.rs:16`, and `INPUT_HELPER_NAMES` is at `core/io.rs:69-85`); the file has 116 lines.
- Limitation: static verification only. No builds, tests or generated-JS comparisons were run.
