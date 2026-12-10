# AUD-0042: Build entry and project config style

- State: `complete`
- Kind: `Style`
- Area: `build.project_config` - build orchestration entry and project configuration: top-level `src/build_system/*.rs` (`build.rs`, `backend_build_context.rs`, `build_profile.rs`, `resource_unions.rs`, `path_validation.rs`, `project_config.rs`, `utils.rs`, `mod.rs`) and `src/build_system/project_config/**`. Excludes `create_project_modules/`, `output/` and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Every production file in the area was read in full. Const-execution limit application in validation.rs was read but excluded from findings by the sweep's const exclusion, so coverage is recorded as partial. No clippy or rustfmt run.`

## What was inspected

Read in full (audited), including module docs, public entry points, principal types, the normal path and the failure paths:

- `src/build_system/mod.rs`
- `src/build_system/build.rs` (failure finalisation helpers; `ProjectCompilation` and `from_successful_boundaries`; execution owner maps; `boundary_module_at` / `boundary_interface_at`; package facade planning and validation; `PackageAssembly`; `ProjectEntry` / `ProjectLinkedModule`; `BackendBuilder`; `BootstrapFailure` / `BuildBootstrap`; output payload and `publish_build_outputs`; `build_project`; `bootstrap_project_build`)
- `src/build_system/backend_build_context.rs`, `build_profile.rs`, `path_validation.rs`, `utils.rs`, `resource_unions.rs`
- `src/build_system/project_config.rs` (`load_project_config`, `compile_project_config_file`, finalisation and validation wrappers)
- `src/build_system/project_config/validation.rs` (declaration dispatch, project record application, builder sections, recursive value validation, output-folder validation)

Read as caller or context evidence (not audited): `src/build_system/output/{writer,manifest,orchestrator,mod}.rs` imports of `utils.rs`; `src/projects/html_project/path_policy.rs`; `src/projects/html_project/external_js/runtime_glue/paths.rs`; `src/build_system/create_project_modules/resource_inputs.rs`; `src/builder/host_requirements.rs`; `src/build_system/tests/create_project_modules_tests.rs` (`compile_project_config_file` callers).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (in full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening text, `Task-reading guide`, `Architectural invariants`, `Selected command and capability surface`, `Project bootstrap` and `Entry and package link planning`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. It is listed under `Never audited`.
- `docs/roadmap/open-audit-findings.md`, `completed_audits_log.md`: no prior Style findings on this area.
- `docs/bug-reports.md`: no overlapping entry.
- Companion Redundancy run AUD-0041 on the same area. Duplicate-ownership issues are filed there and linked here rather than repeated.

## Findings

### AUD-0042-F01: `build.rs` combines link assembly with command orchestration in one 2351-line file

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `build.rs` is 2351 lines with link assembly and command orchestration as separable halves that share only `ProjectCompilation`.

#### Evidence

- `src/build_system/build.rs` is 2351 lines, above the style guide's ~2000-line guidance. Its header (`build.rs:1-11`) lists five responsibilities: the build flow, the `ProjectCompilation` aggregate, entry and linked-module assembly, the backend trait and output records.
- Lines 148-1698 are success-only project aggregation and link planning: symbol-name assignment, execution owner maps, entry reachability, package facade planning, facade validation for `check`, `PackageAssembly` and the owner-bound `ProjectEntry` views. Lines 1700-2347 are command orchestration: `BackendBuilder`, `BuilderSelection`, `BootstrapFailure`, `BuildBootstrap`, output payload types, `publish_build_outputs`, `build_project` and `bootstrap_project_build`.
- The two halves change for different reasons. Link assembly follows `Entry and package link planning` in the build design, while orchestration follows `Project bootstrap` and output publication. They share only `ProjectCompilation` as a handoff type. Failure helpers for both halves sit at the top of the file (92-146), away from their callers.

#### Counter-explanation tested

Keeping the flow and its payload together lets a reader see `build_project` and `ProjectCompilation` in one file. But `build_project` uses only `ProjectCompilation::from_frontend` and the backend trait, so a split leaves one clear input/output boundary. The ~1500-line assembly half is a cohesive unit that would stay within the size guidance on its own.

#### Violated contract or cost

Style guide `Code style and organisation`: "Each module should have one clear responsibility", "Split files by task category". A maintainer changing entry reachability must scroll through backend trait, bootstrap and output publication code, and a reviewer of bootstrap changes meets 1500 lines of link planning. The file header has to describe both halves.

#### Root owner

`src/build_system/build.rs`.

#### Suggested correction

Non-authorising. Move `ProjectCompilation`, its owner maps, entry and package assembly, facade validation, `PackageAssembly` and the `ProjectEntry` views into a focused build-owned link-assembly module (for example `build_system/project_assembly.rs`). Keep `build.rs` as command orchestration, bootstrap, the backend trait and output publication. Move each failure finalisation helper next to its owner.

#### Fix scope and preserved invariants

Pure move with visibility narrowing. Preserve all public and crate APIs consumed by `src/builder/`, `src/projects/` and tests, and the deterministic naming and ordering. Update `index.md` as the documentation rules require.

#### Required validation

`cargo check` for all features and `src/build_system/tests/`.

#### Linked findings

AUD-0042-F02, AUD-0041-F01.

### AUD-0042-F02: `from_successful_boundaries` hides symbol naming and entry assembly in one ~300-line body with a mutating closure

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `from_successful_boundaries` runs about 300 lines and assigns generated names through a closure that mutably captures `all_generated_function_names` (`build.rs:349-364`).

#### Evidence

- `ProjectCompilation::from_successful_boundaries` runs from `src/build_system/build.rs:285` to `589`. In sequence it validates boundaries (291-295), builds owner maps (301-312), assigns source and private symbol names (314-335), assigns generated names (337-396), walks each entry's reachability closure (398-504), builds its resource union (523-531), selects external imports (533-558) and assembles the package (569-574).
- Generated names are assigned through `assign_generated_names` (349-364), a closure that mutably captures `all_generated_function_names` while also taking `names` and `next_index` as `&mut` parameters. The same counter is threaded through the closure and the surrounding loop (365-394).
- The entry loop body (403-567) is about 165 lines of inline worklist, resource and import logic with no named step.

#### Counter-explanation tested

The style guide allows long functions that are "one coherent operation". This body is several separable operations (naming, entry closure, entry resources and imports, package assembly) whose state does not overlap beyond the owner maps. Extracting `assign_function_symbol_names` and `assemble_entry` would not scatter shared state. The guide also names "large closures with mutation" as clever Rust to avoid.

#### Violated contract or cost

Style guide `Readable Rust style`, `Function size` and `Avoid clever Rust`. A reader cannot see the main operation as named steps, and the mutating closure makes it harder to confirm the cross-boundary naming-order invariant described at 337-341.

#### Root owner

`src/build_system/build.rs`, `ProjectCompilation::from_successful_boundaries`.

#### Suggested correction

Non-authorising. Extract a named symbol-name assignment step returning a small named result (source, private, project-generated, per-package generated and all names), written as an explicit loop with no capturing closure, and an `assemble_entry` step for one entry. With AUD-0041-F01, the entry step would call the shared reachability walk.

#### Fix scope and preserved invariants

Local restructuring. Preserve symbol name strings and assignment order (project boundary first, then packages in prefix order), entry ordering, resource-union order and external import order.

#### Required validation

Build assembly and profile-parity tests in `src/build_system/tests/`, plus HTML JS output golden cases that pin generated symbol names.

#### Linked findings

AUD-0041-F01, AUD-0042-F01.

### AUD-0042-F03: The project facade plan is a misnamed four-tuple alias

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `SyntheticProjectContextPlan` is a four-tuple alias (`build.rs:1125-1130`) destructured positionally at `1017-1026` beside the named `FacadeRootPlan`.

#### Evidence

- `type SyntheticProjectContextPlan = (CompiledModuleRef, ModuleRootRole, FxHashSet<CompiledModuleRef>, FacadeReachabilityByModule);` at `src/build_system/build.rs:1125-1130` is the return type of `plan_project_package_facade` (`1219-1258`).
- The caller destructures it positionally at `build.rs:1017-1026` as `(facade_module_ref, facade_surface, selected_base_modules, reachability_by_module)`. `validate_frontend_facade_boundaries` discards it with `let _ =` (1512-1517).
- The plan describes the project package facade (module, role, selected modules, reachability). Nothing in it is specific to synthetic project context. Next to it, `FacadeRootPlan` (1120-1123) is a properly named struct for a similar result.

#### Counter-explanation tested

A tuple alias is cheaper than a struct for a single private caller. The style guide still lists "tuple-heavy returns where a named struct would explain the result" under `Avoid clever Rust`. Two of the four positions are `CompiledModuleRef`-based sets and maps that are easy to swap, and the name points readers at the wrong concept.

#### Violated contract or cost

Style guide `Avoid clever Rust` and the Style checklist on named result types. The name misdirects readers, and positional destructuring is open to swapping errors.

#### Root owner

`src/build_system/build.rs`.

#### Suggested correction

Non-authorising. Replace the alias with a named struct (for example `ProjectFacadePlan { facade_module_ref, facade_surface, selected_base_modules, reachability_by_module }`), matching `FacadeRootPlan`.

#### Fix scope and preserved invariants

Local. Preserve facade validation and assembly behaviour.

#### Required validation

`cargo check`, plus package materialisation and public export route tests.

#### Linked findings

None.

### AUD-0042-F04: One module-ref invariant is enforced through three failure lanes

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `boundary_module_at` mixes `?` and `compiler_bug!` while callers `.expect` it at `297-298` and `637-638` and propagate it at `1030`, `1057` and `1278`.

#### Evidence

- `boundary_module_at` (`src/build_system/build.rs:862-912`) returns `Result<&Module, InfrastructureFailure>`. It uses `?` for missing packages or sidecars, and `compiler_bug!` for a non-successful project or package slot (875-881, 891-897). Its doc says a missing artefact "is a proven internal invariant".
- The callers in `from_successful_boundaries` (`build.rs:296-299`) and `ProjectCompilation::module_at` (`636-639`) then `.expect("module refs were validated during construction")` that `Result`. That turns any infrastructure error into a plain panic without the structured `compiler_bug!` report. `source_domain_for_module_ref` (`694`) and `PackageAssembly::facade_interface` (`1590`) also `.expect` related lookups.
- Other callers propagate the same `Result` with `?` (`1030`, `1057`, `1278`), so the same lookup is fallible, plain-panicking or `compiler_bug!` depending on call site.

#### Counter-explanation tested

`.expect` may be acceptable when construction proved the invariant, as the style guide allows with a locally evident reason. The reason here is local, but the guide and `AGENTS.md` require proven-impossible states to use `compiler_bug!` with a structured report and fallible operational states to use `InfrastructureFailure`. One function giving both answers for one invariant, with callers choosing a third, means a reader cannot tell which lane a corrupted ref enters. No reachable user-input panic was found: refs come from validated owner maps. So this is filed as a lane-presentation issue, not correctness.

#### Violated contract or cost

Style guide `No user-input panics` and `Diagnostics` (keep the `compiler_bug!` and `InfrastructureFailure` lanes visibly separate), and the Style checklist's `unwrap`/`expect` review. A maintainer adding a call site must choose among three behaviours with no rule to follow.

#### Root owner

`src/build_system/build.rs`, `boundary_module_at` and its callers.

#### Suggested correction

Non-authorising. Choose one lane for a ref proven valid by construction. Either make the lookup infallible with `compiler_bug!` throughout (a `ProjectCompilation`-owned accessor) and drop the `Result`, or keep the `Result` and propagate it at every caller. Apply the same choice to the `expect` calls at 694 and 1590.

#### Fix scope and preserved invariants

`build.rs` only. Preserve the success-path behaviour and the infrastructure lane for genuinely fallible package and sidecar lookups during construction.

#### Required validation

`cargo check` and build assembly tests.

#### Linked findings

None.

### AUD-0042-F05: `build_project` writes its `discovery_stops` out-parameter at every return, and one return misses it

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `discovery_stops` is assigned before six returns and missed on the missing-output-settings return (`build.rs:2229-2235`), and the reports match is repeated three times.

#### Evidence

- `build_project` (`src/build_system/build.rs:2109-2258`) documents that `discovery_stops` "receives why optional diagnostic discovery stopped before every return that drops the owning accumulator" (2106-2108). It assigns `*discovery_stops = warning_accumulator.discovery_stops()` separately before each return: 2160, 2167, 2175, 2207, 2219 and 2246.
- The return at `build.rs:2229-2235`, for missing directory output settings, drops `warning_accumulator` without that assignment, so the slot stays at the `NONE` written at 2116.
- The same function also repeats the `match ... { Ok(reports) => Ok(CompilationOutcome::Diagnosed(reports)), Err(errors) => Err(errors) }` conversion three times (2137-2140, 2176-2183, 2208-2215), while `finish_output` writes it as `.map(CompilationOutcome::Diagnosed)` (1959-1961).

#### Counter-explanation tested

An out-parameter lets the function keep its nested `Result<CompilationResult<_>, E>` return type. The cost is that the contract depends on every return site remembering the write. The missed write is on an internal-invariant path, so its impact is small. It still shows that the shape is easy to get wrong.

#### Violated contract or cost

Style checklist: "Do the current tests reveal an API whose shape is easy to misuse?" and "duplicated success or error paths". Each new early return must repeat the write, and the documented contract already fails on one path.

#### Root owner

`src/build_system/build.rs`, `build_project`.

#### Suggested correction

Non-authorising. Write `discovery_stops` once from the accumulator at one exit, for example by moving the post-bootstrap body into an inner function that returns the accumulator's stops alongside its result. Replace the repeated report matches with `.map(CompilationOutcome::Diagnosed)`.

#### Fix scope and preserved invariants

`build_project` only. Preserve result lanes, warning discard on builder errors and discovery-stop reporting on every path that had an accumulator.

#### Required validation

Discovery-stop tests (for example `diagnostic_recovery_*` cases and the SDK and dev-server stop-line tests named in the progress matrix) and build orchestration tests.

#### Linked findings

AUD-0041-F05.

### AUD-0042-F06: Top-level `build_system` layout: an output-owned `utils.rs` and a `mod.rs` without a map

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - three of `utils.rs`'s four helpers are used only by `output/` (plus `file_error` in `html_project/path_policy.rs`), and `mod.rs` has no child map and a misleading "Public Modules" banner.

#### Evidence

- `src/build_system/utils.rs` is a broad "Shared build-system helpers" module (1-5). Three of its four helpers belong to the output subsystem. `should_skip_unchanged_write` (`utils.rs:23-36`) and `file_error_with_rejection_reason` (`utils.rs:68-76`) are used only by `output/writer.rs` and `output/manifest.rs`, and both take output types by fully qualified paths (`crate::build_system::output::WriteMode` at `utils.rs:26` and `28`, `crate::build_system::output::OutputRejectionReason` at `utils.rs:71`). `file_error` (`utils.rs:63-65`) stamps `CompilerStage::Output` and is used by `output/orchestrator.rs`, `output/manifest.rs` and `projects/html_project/path_policy.rs`. Only `stable_content_hash` (`utils.rs:46-53`) is shared outside output (`create_project_modules/resource_inputs.rs`, `html_project/external_js/runtime_glue/paths.rs`).
- So `utils.rs` imports `output` types while `output` imports `utils.rs`, which is a circular module dependency at the top level.
- `src/build_system/mod.rs` (1-23) says the layer owns "project discovery, configuration parsing, and backend orchestration" and lists children under a "Public Modules" banner although every child is `pub(crate)`. It names no child roles and no data flow (bootstrap, then Stage 0, then assembly, then backend, then output). It does not mention `build_profile`, `resource_unions`, `path_validation` or `backend_build_context`.

#### Counter-explanation tested

A shared helper file avoids repeating one-line wrappers, as its header says. That justification fits `stable_content_hash` only. The output helpers have one owning subsystem, which the style guide says should own them ("Avoid broad `utils` modules"). For `mod.rs`, the children are few, but the guide asks that a reader understand responsibilities and important files from `mod.rs` first.

#### Violated contract or cost

Style guide `Code style and organisation` (mod.rs as structural map), the Style checklist's broad-`utils` rule, and `AGENTS.md` "Do not move shared logic into a broad utility module unless it is genuinely shared and ownership remains clear". Output error construction is split across two modules, and readers have no map of the build entry layer.

#### Root owner

`src/build_system/utils.rs` and `src/build_system/mod.rs`, with `src/build_system/output/` as the receiving owner.

#### Suggested correction

Non-authorising. Move `should_skip_unchanged_write`, `file_error` and `file_error_with_rejection_reason` into `output/` (or into `writer.rs`), and give `stable_content_hash` a named owner that matches its build-fact role. Then delete `utils.rs`. Expand `mod.rs` documentation to map each child and the build data flow, and fix the visibility banner.

#### Fix scope and preserved invariants

Moves and doc text only. Preserve the hash algorithm, output failure stage and detail metadata. Update `index.md`.

#### Required validation

`cargo check` and output writer and manifest tests.

#### Linked findings

None.

### AUD-0042-F07: `load_project_config` re-tests `entry_dir.is_dir()` after its single-file guard

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - after the guard at `project_config.rs:134`, the `is_dir()` tests at `163`, `204`, `573` and `600` are always true in production, and `validate_directory_output_settings_if_needed` has one caller.

#### Evidence

- `load_project_config` returns early when `!config.entry_dir.is_dir()` (`src/build_system/project_config.rs:134-137`). After that, it tests `config.entry_dir.is_dir()` again at 163 and 204, and calls `validate_directory_output_settings_if_needed` (185, defined 596-611), which tests it again at 600. `validate_and_apply_compiled_config` tests it a fourth time at 573.
- In production, `compile_project_config_file` is reached only from `load_project_config` (197) after the guard. Its other callers are tests in `src/build_system/tests/` that pass directory projects.
- `validate_directory_output_settings_if_needed` exists only to wrap this redundant test around `validate_directory_output_settings`.

#### Counter-explanation tested

Each re-check is a fresh filesystem stat, so it could guard a directory deleted mid-bootstrap. No such contract is documented, and a vanished root would fail later anyway. The re-checks suggest that single-file inputs can reach these branches, which the guard's own comment (132-133) rules out. The helper `pub(crate) compile_project_config_file` might need the checks for direct callers, but its documented role is directory config, and its test callers use directories.

#### Violated contract or cost

Style checklist: "Early returns or no-op branches whose meaning is unclear without tracing distant state". Readers must trace back to line 134 to learn that four conditionals are always true. That obscures the real single-file versus directory split, and it carries a wrapper function whose only job is the dead branch.

#### Root owner

`src/build_system/project_config.rs`.

#### Suggested correction

Non-authorising. Rely on the guard: drop the later `is_dir()` tests, call `validate_directory_output_settings` directly and delete `validate_directory_output_settings_if_needed`. If `compile_project_config_file` must stay callable on its own, state its directory precondition in its doc or narrow its visibility.

#### Fix scope and preserved invariants

`project_config.rs` only. Preserve single-file no-config policy, absent-config defaults, directory-name defaulting and output-setting validation with aggregated diagnostics.

#### Required validation

Config tests in `src/build_system/tests/` and `project_config/tests/`, and single-file build tests.

#### Linked findings

None.

### AUD-0042-F08: Generated-name map types and imported names are spelled with long qualified paths

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `GeneratedFunctionIdentity`, `PublicDeclarationRecord` and even `CompilerStage` are imported yet qualified inline at the cited lines, and the symbol-map type is spelled out about a dozen times.

#### Evidence

- `GeneratedFunctionIdentity` is imported at `src/build_system/build.rs:70`, yet it is written as `crate::compiler_frontend::semantic_identity::GeneratedFunctionIdentity` in fields at 186, 198, 1669 and 1692.
- The type `Arc<std::collections::HashMap<GeneratedFunctionIdentity, String>>` (or its unwrapped map) is written out in full at 184-189, 196-201, 259-261, 343, 346, 387, 724, 1667-1672 and 1690-1695, alongside `std::collections::HashMap<OriginFunctionId, String>` and `HashMap<ModulePrivateExecutableIdentity, String>` at 180-182 and 1686-1688. The file imports `FxHashMap` but uses `std::collections::HashMap` only through qualified paths.
- `PublicDeclarationRecord` is imported at 66 but qualified at 1093. `PublicReceiverMethodCategory` (1107), `SourceSpan` (232) and `CompilerStage` (2055, and in `validation.rs:621` and `resource_unions.rs:128`) are qualified inline.

#### Counter-explanation tested

Qualified paths can make a stage owner explicit. Here the types are already imported or are plain std types, so the qualification adds no ownership information. The repeated nested generic type hides that these are one concept, a symbol-name map shared with backends.

#### Violated contract or cost

Style guide `Imports`: "Import long paths at module scope, including types used only in signatures." The `ProjectEntry` and `ProjectLinkedModule` field declarations are hard to scan, and a change to the map type (for example to `FxHashMap`) touches about a dozen sites.

#### Root owner

`src/build_system/build.rs`. Minor occurrences in `validation.rs` and `resource_unions.rs`.

#### Suggested correction

Non-authorising. Import `HashMap`, `SourceSpan`, `PublicReceiverMethodCategory` and `CompilerStage` at module scope, use the existing imports, and add named aliases for the shared symbol-name maps (for example `GeneratedFunctionNames`).

#### Fix scope and preserved invariants

Presentation only. Preserve the map types and the `HashMap` versus `FxHashMap` choice consumed by backends unless separately decided.

#### Required validation

`cargo check` and clippy.

#### Linked findings

AUD-0042-F01.

## Checked and clean

- `backend_build_context.rs`: small, documented capability wrapper with clear names.
- `build_profile.rs`: a meaningful enum instead of a release boolean, with one selector. Its WHAT/WHY doc comments repeat themselves on each variant, which is a Comments-kind matter and not filed.
- `path_validation.rs`: one small function with a clear name and lane. The Windows slash rewrite is commented.
- `resource_unions.rs`: clear module documentation, explicit recursive walks, grouped matches and a narrow `ResourceOriginUnion` API with test-only accessors gated.
- `validation.rs` structure: section landmarks, `ConfigSchemaView` and `ValueDiagnosticContext` as justified shared-purpose context structs, the `ValueCheck` enum instead of booleans, and a grouped `apply_project_record_fields` match. Twin forwarders are filed under AUD-0041-F06.
- `compile_project_config_file`: long, but one coherent sequence (containment check, source registration, read, retain, compile, finalise, apply) with landmark comments. Its failure-finalisation duplication is filed under AUD-0041-F02.
- `publish_build_outputs` and `classify_output_failure`: named enums (`PublishedBuildOutput`, `OutputFailureClass`, `OutputWriteStep`) make the failure presentation explicit.
- `BackendBuilder` / `BuilderSelection` / `BackendInvocationFailure`: clear trait boundary keeping builder-owned errors separate from prepared compiler failures.
- `boundary_interface_at` and `generated_owner_for`: consistent infrastructure lane with documented boundary rules.

## Limitations

- No builds, clippy or tests were run.
- Const-execution limit application in `validation.rs` was excluded from findings by the sweep's const exclusion.
- Test files (`validation_tests.rs`, `src/build_system/tests/**`) and `test_support.rs` were read only as caller evidence.
- `src/projects/settings.rs` (`Config`) is outside the area.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: the cited functions, types and lines in `build.rs`, `project_config.rs`, `utils.rs`, `mod.rs`, `validation.rs` and `resource_unions.rs`, and every `utils` import, against the style guide sections each finding cites.
- Result: 8 confirmed, 0 corrected, 0 rejected. All eight remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
