# AUD-0037: HTML project builder redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `projects.html_project.builder` - top-level HTML project builder modules `src/projects/html_project/*.rs`, excluding the `moth_template/`, `external_js/`, `wasm/` and `binding_packages/` subdirectories and tests
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Reachability claims rest on whole-repository text search plus manual call-graph tracing, not on compiling a deletion.`

## What was inspected

Audited in full (every line read):

- `src/projects/html_project/mod.rs`
- `src/projects/html_project/html_project_builder.rs`
- `src/projects/html_project/compile_input.rs`
- `src/projects/html_project/path_policy.rs`
- `src/projects/html_project/output_plan.rs`
- `src/projects/html_project/resource_output_plan.rs`
- `src/projects/html_project/structural_url_renderer.rs`
- `src/projects/html_project/document_config.rs`
- `src/projects/html_project/document_shell.rs`
- `src/projects/html_project/html_slot_plan.rs`
- `src/projects/html_project/js_path.rs`
- `src/projects/html_project/diagnostics.rs`

Read as callee or caller context, not audited:

- `src/projects/html_project/wasm/artifacts.rs` (lines 1-210: `CompiledHtmlWasmModule`, `compile_html_module_wasm`)
- `src/projects/html_project/external_js/runtime_glue/paths.rs` (lines 1-80) and `runtime_modules.rs` (lines 1-60)
- `src/build_system/build.rs` (`ProjectLinkedModule`, `ProjectEntry`, lines 1661-1698)
- `src/build_system/output/output_path.rs` (`OutputPathIdentity`, `output_path_identity`)
- Tests as caller evidence: `src/projects/html_project/tests/html_project_builder_tests.rs` (lines 440-640, 715-760), `tests/resource_output_plan_tests.rs` (reserved-path tests by search), `wasm/tests/artifacts_tests.rs` (lines 25-75, 186-230), `tests/js_path_tests.rs` (lines 270-300), `tests/document_config_tests.rs` (default comparison by search)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening authority text, `Architectural invariants`, `HTML project builder` (all subsections), `Resource linking and output placement` (all subsections) and `Output ownership`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `projects.html_runtime_glue` (AUD-0026) covers `external_js/runtime_glue/` only and treated `html_project_builder.rs` output assembly as context. AUD-0026 recorded the glue shared-path exception and the reuse of `runtime_module_output_path` for preflight and emission as intentional; nothing here contradicts that.
- `docs/roadmap/completed_audits_log.md` and closed reports AUD-0020 (backend feature validation gate ordering in `html_project_builder.rs`), AUD-0022/AUD-0025 (numeric-proof threading through `compile_input.rs`, `js_path.rs`) and AUD-0026: no overlapping finding.
- `docs/roadmap/open-audit-findings.md`: no candidate findings. Sibling in-progress runs AUD-0029/0030 (`backends.js.lowering`) and AUD-0041/0042 (`build.project_config`) cover adjacent owners, not these files.
- `docs/bug-reports.md`: the only `html_project` entry concerns `moth_template/bundle.rs` containment roots, which is outside this area.
- Active plans: none in `docs/roadmap/plans/` targets the HTML builder. The const-foundation plan and the syntax migration exclusions do not touch these modules beyond the folded-value types they consume.

## Findings

### AUD-0037-F01: Resource emission re-checks destination conflicts the resource plan already rejected

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - every builder output (page, Wasm companions, compiled artefacts, runtime modules via the same `runtime_module_output_path`) is reserved in `HtmlResourceOutputPlan` under `OutputPathIdentity` before `emit_planned_resource_outputs` runs, so its exact-`PathBuf` re-check (`html_project_builder.rs:781-806`) cannot fire in production and its only exercising test builds an unreserved `output_paths` state.

#### Evidence

`HtmlResourceOutputPlan` is the documented owner of byte-free placement and conflict preflight (`mod.rs:7-11`, `resource_output_plan.rs:1-10`). It rejects both directions of resource-versus-builder collisions through normalised `OutputPathIdentity` keys:

- `reserve_identity` rejects a builder path that an already planned resource record holds (`resource_output_plan.rs:211-238`).
- `plan_one_origin` rejects a resource whose identity is already in `builder_output_paths` (`resource_output_plan.rs:436-449`) and deduplicates or rejects resource-versus-resource identities through `record_by_output` (`resource_output_plan.rs:392-434`).

`build_backend` reserves every builder output before resource emission: the page HTML in `plan_entry` (`resource_output_plan.rs:175`), the Wasm-mode JS and Wasm paths (`html_project_builder.rs:241-257`), every compiled artefact including glue (`html_project_builder.rs:288-303`) and every runtime module path (`html_project_builder.rs:367-378`). The runtime module reservations use `planned_runtime_module_output_paths`, which maps the same specifiers through the same `runtime_module_output_path` that `emit_build_runtime_modules` later emits (`external_js/runtime_glue/paths.rs:37-50`, `runtime_modules.rs:44`). Provider assets enter through `plan_provider_runtime_asset`, which uses `plan_one_origin` (`resource_output_plan.rs:269-278`).

`emit_planned_resource_outputs` then repeats the check with weaker exact-`PathBuf` keys (`html_project_builder.rs:781-806`):

- `output_paths.contains(&record.output_path)` re-tests resource records against the same builder paths already reserved under a stronger identity.
- `!pending_output_paths.insert(...)` re-tests record uniqueness that `record_by_output` already guarantees.
- On failure it recomputes an artefact label with a second copy of the `FileKind` label match (`html_project_builder.rs:784-793`, duplicating `html_project_builder.rs:291-296`).

Its only callers are `build_backend` (`html_project_builder.rs:386`) and three unit tests. The test that exercises the branch, `resource_destination_collision_preflights_before_read` (`tests/html_project_builder_tests.rs:451-509`), has to construct a state production cannot reach: an `output_paths` entry that was never reserved in the plan. The equivalent reachable rejection is already owned by `reserved_html_output_rejects_resource_planning` and `reserved_javascript_glue_output_rejects_resource_planning` in `tests/resource_output_plan_tests.rs:445-520`.

#### Counter-explanation tested

- *Defence in depth before byte IO.* The design requires all output conflicts to validate before content IO (`build-system-design.md` > `Conflicts and content IO`). That requirement is already met by the plan, which runs before any read. A second check with weaker keys cannot catch anything the first misses: `OutputPathIdentity` folds case and separators, while `PathBuf` equality does not.
- *A builder path might reach `output_paths` unreserved.* Every push into `output_files` and `output_paths` comes from the compiled artefact loop or `emit_build_runtime_modules`, and both sets are reserved first (traced above). The glue sharing `continue` (`html_project_builder.rs:311-318`) skips only an already-reserved path.
- *`output_paths` is still needed.* It is. `emit_build_runtime_modules` uses it to catch builder-versus-builder clashes, which the plan intentionally leaves to builder checks (`resource_output_plan.rs:181-185`). Only the resource re-check and its parameters are redundant.

Disproving evidence would be a production path that adds a builder output to `output_files` without a `reserve_*_output_path` call, or a resource record added after `into_records`.

#### Violated contract or cost

`AGENTS.md`: one owner for each rule, no duplicate validators. Two collision checks with different identity rules invite drift: a future change to one (for example, a new artefact kind label) has to be mirrored in a check that cannot fire. The duplicate label match and the unreachable-state test are carried cost.

#### Root owner

`HtmlResourceOutputPlan` (`resource_output_plan.rs`) owns resource destination conflicts. `emit_planned_resource_outputs` should only resolve source attachments.

#### Suggested correction

Non-authorising. Delete the collision branch and the `output_files` / `output_paths` parameters from `emit_planned_resource_outputs`, keeping the missing-source internal failure. Remove `resource_destination_collision_preflights_before_read` or fold any unique assertion (the no-hash guarantee) into the plan-level reserved tests. If an artefact-kind label is still needed in one place, keep the single match at the reservation site.

#### Fix scope and preserved invariants

Limited to `html_project_builder.rs` and its test file. Preserve diagnostic identity (`ResourceOutputPathReserved` from the plan), the byte-free preflight ordering and deterministic output order.

#### Required validation

Filtered `html_project` unit tests, especially `resource_output_plan_tests` reserved-path cases and the remaining `emit_planned_resource_outputs` tests, plus the HTML resource integration cases under `tests/cases/`.

#### Linked findings

None.

### AUD-0037-F02: Per-entry compile records re-package `ProjectEntry` and `Module` facts three times

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - the projection and the mixed `module.executable` / `compile_input` reads in `js_path.rs:148`, `170` are as described; corrected the test evidence, since `tests/js_path_tests.rs` never constructs `HtmlModuleCompileInput` (only `wasm/tests/artifacts_tests.rs:41` and `:157` do).

#### Evidence

`HtmlModuleCompileContext` carries the whole `ProjectEntry` and documents why: keeping the entry as one owner-bound unit "prevents a route from combining facts from different module assemblies" (`compile_input.rs:45-60`). `compile_one_module` immediately destructures it (`html_project_builder.rs:549-570`) and rebuilds two overlapping records:

- `HtmlModuleCompileInput` (`compile_input.rs:24-43`) is a field-by-field projection of `module.executable` and `entry_metadata`: `hir_module`, `path_table`, `resource_table`, `type_environment`, `borrow_facts`, `numeric_proofs`, `const_fragments`, `root_activity`, `external_package_registry` (`html_project_builder.rs:697-712`). It also re-carries `slot_plan`, `project_name`, `document_config` and `build_profile` from the context.
- `HtmlJsCompileInput` (`js_path.rs:97-125`) re-carries `module`, `external_imports`, `linked_modules` and all four name maps from `ProjectEntry` one-to-one, plus `compile_input`, `route` and `structural_url_renderer`.
- `route` and `structural_url_renderer` sit in the context, then travel beside `compile_input` to both paths (`html_project_builder.rs:714-735`).

The JS path therefore reads one module through two routes. It takes `hir_module`, `type_environment`, `reachability` and `numeric_proofs` from `compile_input` but `resource_table` and `path_table` from `module.executable` (`js_path.rs:147-148`, `js_path.rs:164-171`), although `compile_input.resource_table` and `compile_input.path_table` hold the same values. Tests do not need the projection either: its only test constructors, `wasm/tests/artifacts_tests.rs:41-63` and `:157`, build it from a real `Module`. `tests/js_path_tests.rs` does not construct it.

#### Counter-explanation tested

- *The Wasm path needs a narrower view.* It consumes `HtmlModuleCompileInput` without linked modules or name maps. Narrowing is legitimate, but the JS path receives both the narrow projection and the raw `Module`, so it gains no isolation. The record is a projection of one owner, not a separate lifetime or invariant.
- *Explicit parameters show dependencies.* The style guide prefers explicit parameters when grouping would hide them. Here the same dependency is stated two or three times, and the re-split is what lets a consumer pick a field from either source.
- *Numeric-proof pairing (AUD-0022).* The `numeric_proofs` doc (`compile_input.rs:33-37`) relies on the executable and its proofs travelling together. Reading both from `module.executable` keeps that pairing more directly than a copied reference.

Disproving evidence would be a caller that builds `HtmlModuleCompileInput` from parts of different modules on purpose.

#### Violated contract or cost

`AGENTS.md`: no parallel structs or context objects whose main effect is another navigation step, and one owner per fact. The documented reason for keeping `ProjectEntry` whole is undone one function later. Each new per-module fact has to be threaded through three records, and the JS path already mixes the two sources.

#### Root owner

`compile_input.rs`, `html_project_builder.rs::compile_one_module` and `js_path.rs::HtmlJsCompileInput`. The `wasm/artifacts.rs` consumer is outside this area and should follow whichever shape is chosen.

#### Suggested correction

Non-authorising. Keep one per-entry record: either pass `&ProjectEntry` (with the slot plan, route, renderer and document settings) to both paths and let each read `module.executable` directly, or keep `HtmlModuleCompileInput` as the only module view and remove `module` and the duplicated name maps from `HtmlJsCompileInput`. Either way, make the JS path read resource and path tables through the same source as the other executable facts.

#### Fix scope and preserved invariants

`compile_input.rs`, `html_project_builder.rs`, `js_path.rs`, with mechanical updates to `wasm/artifacts.rs` and the tests that construct these records. Preserve output bytes, numeric-proof pairing and validation gate ordering.

#### Required validation

`cargo check`, filtered `html_project` unit tests (`js_path_tests`, `wasm::tests::artifacts_tests`) and HTML JS plus HTML-Wasm integration cases.

#### Linked findings

AUD-0038-F03 (the inline fully qualified name-map types in `HtmlJsCompileInput` disappear if this record goes).

### AUD-0037-F03: `HtmlRouteOutputPlan` stores an impossible JS-only state and is derived twice per Wasm entry

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - `plan_wasm_output_from_route` is the only constructor, always returns `Some`, is called twice per Wasm entry (`html_project_builder.rs:227`, `wasm/artifacts.rs:112`) and forces the `expect` at `wasm/artifacts.rs:188-191`; corrected the fix scope, because `tests/output_plan_tests.rs` has no Wasm-plan test today, so Wasm placement is pinned only by `wasm::tests::artifacts_tests`.

#### Evidence

- `HtmlRouteOutputPlan` documents `js_path` and `wasm_path` as "`None` for JS-only builds" (`output_plan.rs:32-48`). Its only constructor, `plan_wasm_output_from_route`, always returns `Some` for both (`output_plan.rs:55-75`), and the builder calls it only when Wasm is enabled (`html_project_builder.rs:227`). No JS-only plan exists.
- Consumers pay for the dead state. The builder guards with `if let Some` (`html_project_builder.rs:243-256`) and `wasm/artifacts.rs:188-191` unwraps with `expect("Wasm plan always has a js_path")`.
- The same plan is derived twice from the same route: once in `build_backend` for reservation (`html_project_builder.rs:227`) and again inside `compile_html_module_wasm` for emission (`wasm/artifacts.rs:112`).
- The constructor's `if route.route_base.as_os_str().is_empty()` branch (`output_plan.rs:56-68`) duplicates what `PathBuf::new().join("index.html")` already yields (`"index.html"`).
- The struct also needs `#[allow(clippy::struct_field_names)]` (`output_plan.rs:39`) for its `*_path` fields.

#### Counter-explanation tested

- *Keeping preflight and emission on one function is deliberate.* AUD-0026 accepted the analogous reuse of `runtime_module_output_path`. That argument supports one derivation function, which stays. It does not require two evaluations or `Option` fields. Passing the reserved plan into the Wasm path makes the reserved and emitted paths identical by construction rather than by recomputation.
- *Future JS-only use.* JS-only output takes `route.logical_html_path` directly (`js_path.rs:300-309`). A speculative variant is not a current requirement.

#### Violated contract or cost

`AGENTS.md`: no speculative scaffolding, and derive values once. The dead `None` state forces an `expect` panic path in production code that the style guide asks to avoid without a proven invariant.

#### Root owner

`output_plan.rs`. The builder and `wasm/artifacts.rs` are its consumers.

#### Suggested correction

Non-authorising. Make the three paths non-optional, drop the empty-base branch and the lint allowance, compute the plan once in `build_backend` and pass it to `compile_html_module_wasm` instead of recomputing it from `route`.

#### Fix scope and preserved invariants

`output_plan.rs`, `html_project_builder.rs` and `wasm/artifacts.rs`. `tests/output_plan_tests.rs` currently has no `plan_wasm_output_from_route` test, so root and nested Wasm placement is pinned only by `wasm::tests::artifacts_tests`. Preserve exact output paths for root and nested routes in both build modes.

#### Required validation

`output_plan_tests`, `wasm::tests::artifacts_tests` (nested route case) and the HTML-Wasm integration lane.

#### Linked findings

AUD-0037-F04 (the same Wasm result handoff).

### AUD-0037-F04: The Wasm result adapter exists only to drop a dead `debug` field

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `CompiledHtmlWasmModule::debug` has no reader besides the `let _debug` binding at `html_project_builder.rs:880`; the toggles print inside `compile_html_module_wasm` before the field is set.

#### Evidence

- `CompiledHtmlModuleArtifacts` (`html_project_builder.rs:868-886`) has exactly the fields of `CompiledHtmlJsModule` (`js_path.rs:90-94`): `output_files` and `html_output_path`.
- `CompiledHtmlModuleArtifacts::from_wasm` binds `let _debug = compiled_wasm.debug;` with the comment "Keep the debug struct alive through compilation so toggles can expose it without changing external interfaces" (`html_project_builder.rs:877-885`). The binding drops the value immediately.
- `CompiledHtmlWasmModule::debug` (`wasm/artifacts.rs:85-92`) has no other reader in the repository. The debug toggles already consume the same outputs inside `compile_html_module_wasm` through `emit_debug_outputs_if_enabled(&debug_outputs)` (`wasm/artifacts.rs:180-186`) before the field is set. The Wasm tests read only `output_files` and `html_output_path`.

#### Counter-explanation tested

- *Debug toggles need the payload.* They print inside `compile_html_module_wasm`. Nothing downstream of the builder can see the field, so storing it serves no toggle.
- *Separate result types keep the backends independent.* The JS path is converted field by field into the same shape (`html_project_builder.rs:737-740`), so the builder already treats both results as one type.

#### Violated contract or cost

`AGENTS.md`: remove dead code and wrapper types whose only effect is another step. The comment states a purpose that the code does not serve.

#### Root owner

The builder's result handoff in `html_project_builder.rs`. The dead field lives in `wasm/artifacts.rs` (outside this area, read as callee).

#### Suggested correction

Non-authorising. Remove the `debug` field from `CompiledHtmlWasmModule` (the toggles keep printing in place) and have both paths return one shared result type, deleting `CompiledHtmlModuleArtifacts` and `from_wasm`.

#### Fix scope and preserved invariants

`html_project_builder.rs`, `js_path.rs`, `wasm/artifacts.rs`. Preserve debug-toggle output and emitted artefacts.

#### Required validation

`cargo check`, `wasm::tests::artifacts_tests` and a quick HTML-Wasm integration case.

#### Linked findings

AUD-0037-F03.

#### Resolution 2026-12-03

Both HTML lowering paths return the same two-field artifact type. The Wasm adapter and discarded debug field are gone. Focused HTML-Wasm tests and release output parity passed.

### AUD-0037-F05: HTML root-slot names are listed independently at registration and interpretation

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the seven names are listed at `html_project_builder.rs:444-452` and matched as literals in `html_slot_plan.rs:82-136`, with unmatched names reaching the internal failure at `:137-145`; low impact as stated.

#### Evidence

- `frontend_surface` registers the builder's root slots from an inline array: `title`, `description`, `lang`, `favicon`, `body_style`, `stylesheets`, `head` (`html_project_builder.rs:442-454`).
- `plan_html_entry_slots` interprets the same names as string literals in a match (`html_slot_plan.rs:82-136`). Any registered name the match lacks reaches `other =>` and becomes an internal failure at build time (`html_slot_plan.rs:137-145`).

#### Counter-explanation tested

- *The compiler validates destinations without knowing their meaning* (`html_project_builder.rs:442-443`). That separation is between compiler and builder and is preserved. The duplication is inside the builder, where registration and interpretation are one owner's policy.
- *Seven literals are cheap.* Adding or renaming a slot needs two coordinated edits in two files, and a mismatch is found only when a project uses the slot, which this run cannot measure as frequent. The cost is real but small, hence a low-impact finding.

#### Violated contract or cost

`AGENTS.md`: keep one owner for each fact. `build-system-design.md` > `Entry and fragment assembly`: the builder slot plan "interprets the registered named fragments once". Registration and interpretation should name that set once.

#### Root owner

`html_slot_plan.rs`, which owns slot meaning.

#### Suggested correction

Non-authorising. Publish the slot names once from `html_slot_plan.rs` (a constant list or a small enum with its spelling), register from that list in `frontend_surface`, and match against the same definitions.

#### Fix scope and preserved invariants

`html_slot_plan.rs`, `html_project_builder.rs`. Preserve slot spelling, diagnostics and processing order.

#### Required validation

`html_slot_plan_tests` and the builder-slot integration cases.

#### Linked findings

None.

## Checked and clean

- **Resource plan indexes.** `record_by_output` (collision detection) and `record_by_origin` (renderer lookup) are documented as distinct access paths over one `records` vector (`resource_output_plan.rs:140-150`). They are derived indexes, not competing authorities.
- **`PlannedResourceOutput::uses`.** Production writes it and tests assert on it, but no production consumer reads it today. The design names per-use URL contexts and authored use spans as planned facts (`Exact resource unions`, `URL contexts`), and `ResourceUrlContext` currently has one variant by design. Not filed: this is a design-named record field rather than an obsolete path. A future Redundancy run should recheck it if no consumer appears.
- **`reserve_builder_output_path` versus `reserve_compiler_output_path`.** These differ in failure lane (authored diagnostic versus internal failure), not duplicated behaviour.
- **`display_origin`, `package_output_prefix` and `package_origin_tag`.** Single owners. The comment at `resource_output_plan.rs:600-601` explains why package hex encoding stays separate from URL percent-encoding.
- **Glue sharing (`is_shared_glue_output`).** It is the single documented exception (`External JavaScript`) and was already accepted by AUD-0026.
- **`StructuralUrlRenderer`.** One owner for resource and site-root URL text. `lowering_map` and `render_owned` share `render_resource_origin` rather than duplicating relative-path logic.
- **Document shell versus slot plan.** `document_shell.rs` owns fallbacks and escaping, and `html_slot_plan.rs` owns source order and URL rendering. Both output modes consume the same shell (`js_path.rs:447-455`, and `wasm/artifacts.rs` through `emit_html_wasm_artifacts`).
- **`render_entry_fragments`.** One implementation shared by the JS and Wasm paths (`js_path.rs:362`, `wasm/artifacts.rs:130`).
- **`append_startup_fault_report`.** Shared with `wasm/js_bootstrap.rs` rather than duplicated. A similar entry-failure snippet in `backends/js/emitter.rs:198-203` is outside this area and serves the standalone JS lowerer.
- **Config parsing twice.** `validate_project_config` and `build_backend` both call `parse_html_site_config` and `parse_html_document_config`. The split follows the `BackendBuilder` trait contract (validation before compilation, typed values after it), which this area does not own. Not filed.
- **`HtmlDocumentConfig::default()` versus parse literals.** The defaults appear twice (`document_config.rs:25-39` and the literals in `parse_html_document_config`). `Default` is test-only, and `tests/document_config_tests.rs:58` pins the two equal, so drift fails a test. Not filed.
- **`HtmlEntryPathPlan::is_directory_build`.** This flag always equals `resolved_source_root.is_some()` (`path_policy.rs:13-45`). It is a minor parallel field in a 70-line file and was noted but not filed as a separate finding. A fix to F02 or F03 could remove it cheaply.
- **`plan_union` missing-span failure.** It is constructed twice with the same message (`resource_output_plan.rs:303-311`, `351-357`). This is trivial local repetition and was not filed.

## Limitations

- Static inspection only. No deletion was compiled and no tests were run.
- Subdirectories `moth_template/`, `external_js/`, `wasm/` and `binding_packages/` were read only where they are direct callees. F03 and F04 name fixes that touch `wasm/artifacts.rs` because the root cause crosses that boundary.
- No syntax-migration or const-execution code is in this area. `html_slot_plan.rs` consumes folded-value pieces, which are stable semantics, so nothing was excluded.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: every cited location in `html_project_builder.rs`, `resource_output_plan.rs`, `compile_input.rs`, `js_path.rs`, `output_plan.rs`, `html_slot_plan.rs`, `diagnostics.rs`, and the callees `wasm/artifacts.rs` and `external_js/runtime_glue/{paths,runtime_modules}.rs`; test callers of `emit_planned_resource_outputs`, `HtmlModuleCompileInput` and `plan_wasm_output_from_route`; active plans (Wasm, runtime title, contextual constants) for overlap; `docs/bug-reports.md` and earlier audits for duplicates.
- Result: 3 confirmed (F01, F04, F05), 2 confirmed with correction (F02, F03), 0 rejected. All five remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
