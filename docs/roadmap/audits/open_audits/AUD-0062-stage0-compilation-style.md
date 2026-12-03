# AUD-0062: Stage 0 compilation style

- State: `complete`
- Kind: `Style`
- Area: `build.stage0.compilation` - Stage 0 module compilation scheduling and boundary publication in `src/build_system/create_project_modules/`: `compilation.rs`, `compilation/{canonical,deferred_check_only,single_file}.rs`, `compiled_boundary.rs`, `module_artifact_store.rs`, `generated_store.rs` and `config_boundary.rs`. Excludes discovery files (AUD-0043/0044), module inventory, graph, preparation and namespace files, and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. The worktree HEAD is `bd57466e`, which adds documentation-only commits on top of `4d054da6`; `git diff 4d054da6 HEAD -- src` is empty. `rustfmt` and `clippy` were not run. Formatting observations come from reading the committed source.

## What was inspected

Read in full, following the normal path and the failure paths of each entry point:

- `src/build_system/create_project_modules/compilation.rs` (3549 lines): module header, publication tail, `BoundaryPremergeFailure` and donor plumbing, provider indexes, package ordering, package boundary preparation and collision cleanup, `discover_source_package_inventories`, `prepare_source_package_check_only_jobs`, `compile_source_package_inventories`, `compile_directory_frontend` and `compile_directory_frontend_in_premerge_lane`
- `src/build_system/create_project_modules/compilation/canonical.rs`: contexts, `build_source_provider_dependencies`, `classify_check_only_providers`, `compile`, `compile_prepared`, `compile_check_only_job`, `compile_check_only_batches`, `compile_module_waves_in_premerge_lane`
- `src/build_system/create_project_modules/compilation/deferred_check_only.rs`
- `src/build_system/create_project_modules/compilation/single_file.rs`
- `src/build_system/create_project_modules/compiled_boundary.rs` (probe metric field list at `:1306-1560` skimmed)
- `src/build_system/create_project_modules/module_artifact_store.rs`
- `src/build_system/create_project_modules/generated_store.rs`
- `src/build_system/create_project_modules/config_boundary.rs`

Context read, not audited: `src/build_system/create_project_modules/source_loading.rs:255-345`, `src/compiler_frontend/source/database.rs:1225-1290`, `src/build_system/build.rs:85-145`, caller evidence in `src/build_system/tests/compilation_tests.rs`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Compiler input and result boundary` through `Compiled module artefact`
- `docs/build-system-design.md`: opening authority text, `Task-reading guide`, `Architectural invariants`, `Deterministic scheduling and graph outcomes` (all subsections), `Generated-function boundary`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` row `build.stage0`, `docs/roadmap/completed_audits_log.md` (AUD-0002).
- Open reports AUD-0041/0042 (build/project config), AUD-0043/0044 (Stage 0 discovery), AUD-0045 (compiler messages core) and AUD-0053/0054 (frontend module compilation). AUD-0042-F01 (the oversized `build.rs`) and AUD-0054-F01/F02 (an oversized function and inline long paths in `module_compilation`) are the same patterns in neighbouring areas. They are not duplicates.
- Sibling Redundancy run AUD-0061 on the same area. Findings here stay on presentation and local structure. Duplicated behaviour is filed there.
- `docs/bug-reports.md`: no entry covers these files.

## Findings

### AUD-0062-F01: `compilation.rs` is a 3549-line parent that holds the source-package lane, collision cleanup and publication, and its header names none of them

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `compilation.rs` is 3549 lines, its header (`:1-5`) names only single-file and directory compilation, and the responsibility table matches the item boundaries in the file.

#### Evidence

`compilation.rs` is the module root for `compilation/{canonical,deferred_check_only,single_file}.rs` (`:90-92`). Its header says only "Single-file and directory frontend compilation" and that "focused compilation internals live in private child modules" (`:1-5`). The file actually holds:

| Lines | Responsibility |
|---|---|
| `:98-345` | publication tail (`ModuleBoundaryPublication`, `publish_module_and_generated`, `publish_compiled_module`, materialisation seeding) |
| `:369-1012` | `BoundaryPremergeFailure`, report donors, premerge-to-report conversion, source-owner finalization of package inventories |
| `:1014-1445` | provider and package dependency indexes, template-prelude ordering, the package Kahn schedule |
| `:1448-2377` | package boundary preparation, deferred collision reporting and four route-collision cleanup walks |
| `:2380-2940` | package discovery, check-only preparation and package compilation |
| `:2944-3549` | directory frontend entry and its premerge lane |

The single-file lane, which the header names first, lives in `compilation/single_file.rs`. `canonical.rs:1-4` says "The parent module retains package/project inventory orchestration and publication contracts", which is closer to the truth than the parent's own header. The file is 1.8 times the style guide's ~2000-line guidance. A reader looking for package scheduling or collision cleanup has to scan the whole file.

#### Counter-explanation tested

- *The source-package lane and the directory lane share private helpers, so one file keeps visibility narrow.* The children already reach parent items through `super::` (`canonical.rs:67-71`, `single_file.rs:79-84`, `deferred_check_only.rs:22-26`). A `compilation/source_packages.rs` child can do the same with `pub(super)` items. Nothing needs the items to share a file.
- *Splitting moves code without changing behaviour.* The style guide asks for exactly this when responsibilities change independently. Package collision cleanup, publication and directory orchestration change for unrelated reasons.

#### Violated contract or cost

Style guide > `Code style and organisation`: "Split files by task category. Aim for files under ~2000 lines" and "A reader should understand the module's responsibilities and important files by opening `mod.rs` first." The header does not map the module or its children and misdescribes where the bulk of the code lives.

#### Root owner

`src/build_system/create_project_modules/compilation.rs`.

#### Suggested correction

Non-authorising. Move the source-package lane (`:1448-2940` plus `SourcePackageModuleInventory` and the package ordering helpers) into a `compilation/source_packages.rs` child, and the premerge failure and donor types into a `compilation/premerge_failure.rs` child. Keep the parent as the entry point with the directory lane, the publication tail and a header that maps each child. Moves only, no semantic change.

#### Fix scope and preserved invariants

`compilation.rs` and new sibling files. Preserve visibility (`pub(super)` and `pub(crate)` sets), the test module path, package-prefix reporting order and every failure lane.

#### Required validation

`cargo check`, `cargo clippy`, `src/build_system/tests/compilation_tests.rs`, and `index.md` updated for the new files.

#### Linked findings

F02 (the long functions inside this file), AUD-0042-F01 (the same pattern in `build.rs`).

### AUD-0062-F02: The two frontend orchestrators are 550 to 590-line functions built around immediately invoked closures

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction - the directory (`:3061-3524`) and single-file (`:460-775`) closures, the duplicated `1.` landmark and the closure that commits into `completed_source_packages` all check out, but the `finish_source_owner_in_failure` closure (`:2215-2233`) is about 17 lines with three `?` uses, not four lines; the evidence and suggestion now say so.

#### Evidence

- `compile_directory_frontend_in_premerge_lane` (`compilation.rs:2999-3549`) wraps about 460 lines in `let result = (|| -> Result<..> { .. })();` (`:3061-3524`) so its early returns reach the finalization tail at `:3525-3548`. The step landmarks are inconsistent. `// 1. Setup path resolution` (`:3021`) is followed by a second `// 1. Build package namespaces` (`:3076`) and `// 2. Prepare every project facade root` (`:3123`), and nothing marks the later discovery, check-only, config resolution and compilation phases.
- `compile_single_file_frontend_with_target` (`compilation/single_file.rs:229-821`) does the same with `(|| -> Result<..> { .. })()` at `:460-775`. Its numbered landmarks stop at step 4 (`:403`).
- `compile_source_package_inventories` (`compilation.rs:2682-2940`) uses two closures as try-blocks. The first (`:2733-2805`) mutates `completed_source_packages` from inside the closure by calling `preflight`, `reserve_commit` and `commit`. The second runs at `:2841-2889`.
- `finish_source_owner_in_failure` uses a fourth closure (`compilation.rs:2215-2233`), about 17 lines, to get `?` for three fallible calls.

#### Counter-explanation tested

- *The closures guarantee that every early return still runs the finalization tail. That is a real invariant: no live span owner or unfinished table may be dropped.* The invariant is real. A named function returning `Result` gives the same guarantee, because the caller still runs the tail after the call returns. It also gives the body a name, a signature listing what it borrows, and a size a reader can hold.
- *Splitting would scatter state across many parameters.* The closures already capture about a dozen locals. Writing them as parameters exposes the dependencies the closure hides, which is what the style guide asks for. Where the list gets long, the existing `BoundaryCompilationContext` pattern applies.

#### Violated contract or cost

Style guide > `Avoid clever Rust`: avoid "large closures with mutation". Style guide > `Readable Rust style`: "The main function for a module or pass should also read as a sequence of named steps". Style guide > `Function size`: usually under ~200 lines. A reader has to scroll 460 lines to see where the closure ends and which tail it reaches, and the duplicated `1.` landmarks make the step order harder to follow.

#### Root owner

`src/build_system/create_project_modules/compilation.rs` and `compilation/single_file.rs`.

#### Suggested correction

Non-authorising. Turn each closure body into a named function (for example `compile_directory_boundaries(..) -> Result<ProjectFrontendCompilation, BoundaryPremergeFailure>` and `compile_single_file_boundary(..)`), keep the finalization tail in the caller, and renumber the landmarks so each names one phase. Replace the two package closures with named per-package helpers. Replace the short closure in `finish_source_owner_in_failure` with plain statements or a named helper.

#### Fix scope and preserved invariants

The two files. Preserve the guarantee that every exit runs source-owner finalization, failure precedence, timing-scope attribution and package-prefix order.

#### Required validation

`cargo check` with and without `timers` and `boracle`, the compilation, scheduling-budget and single-file tests, and `just validate`.

#### Linked findings

F01, AUD-0061-F01 and AUD-0061-F07 (the duplicated tails these closures feed), AUD-0054-F01 (a 770-line function in `module_compilation`).

### AUD-0062-F03: Module compilation calls are written twice under `cfg(feature = "timers")`, around a 14-argument signature with six coupled `Option` overrides

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `compile_prepared` has 14 non-self parameters with six `Option` overrides, its only two callers pass all-`None` or all-check-only values, and both callers plus `compile_module` and single-file `prepare_module` duplicate the call under `cfg(feature = "timers")` while sibling calls already use an argument-level cfg attribute.

#### Evidence

- `DirectoryModuleCompileContext::compile_prepared` (`compilation/canonical.rs:711-728`) takes 14 parameters. Six are `Option` overrides (`build_config_values_override`, `check_only_provider_bindings`, `check_only_source_package_dependencies`, `external_packages`, `external_dependency_resolution_table`, `module_error_allowance_override`), plus a timers-only context.
- The overrides travel together. The canonical caller `compile` passes `None` for all six (`:671-705`). The check-only caller passes `Some` for the first five and the remaining allowance for the sixth (`:935-971`). No caller mixes them in any other way.
- Each caller writes the whole call twice, once under `#[cfg(feature = "timers")]` and once under `#[cfg(not(feature = "timers"))]` (`compile` at `:669-706`, `compile_check_only_job` at `:933-971`). That gives four near-identical blocks of 13 to 14 positional arguments. The same doubling appears for `compile_module` (`:833-847`) and for `prepare_module` in `single_file.rs:609-633`.
- The same files already use the simpler form, a cfg attribute on the argument itself: `single_file.rs:720-721` (`#[cfg(feature = "timers")] timing_module_context,`), `compilation.rs:1576-1577`, `:2501-2502`. `compile_prepared` itself declares its parameter that way (`canonical.rs:727`).

#### Counter-explanation tested

- *The cfg-attribute form might not work for these calls.* It already works for `compile_module_for_boracle` and `prepublish_facade_routes` in the same files, and `compile_prepared` already uses the attribute on its declaration.
- *Separate `Option`s let the check-only path vary each override.* No caller varies them independently. The canonical path is "no overrides" and the check-only path is "all overrides from one `CheckOnlyModuleCompilationJob`".

#### Violated contract or cost

Style guide > `Avoid clever Rust`: avoid "boolean-heavy APIs where an enum would explain the state". Style guide > `Readable Rust style`: prefer "enums for meaningful states". Six coupled options encode one two-state choice, the positional `None`/`Some` columns are easy to misalign, and every signature change has to be made in four duplicated blocks that differ by one line.

#### Root owner

`src/build_system/create_project_modules/compilation/canonical.rs`, with the same doubling in `single_file.rs`.

#### Suggested correction

Non-authorising. Replace the six options with one `Option<CheckOnlyOverrides<'_>>` (or a two-variant enum) built from the check-only job, and pass the timing context with a `#[cfg(feature = "timers")]` attribute on the argument. That leaves one call per caller.

#### Fix scope and preserved invariants

`canonical.rs` and `single_file.rs:609-633`. Preserve check-only isolation from canonical shell indexes, the shared remaining module allowance and timing attribution.

#### Required validation

`cargo check` with and without `timers`, check-only tests (`diagnostic_recovery_stopped_check_only_unit_treats_unvisited_provider_as_stopped_work` and its neighbours), and `just validate`.

#### Linked findings

F04.

### AUD-0062-F04: Context constructors and the publication tail reintroduce the positional lists their types were meant to remove

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction - the 13-argument `BoundaryCompilationContext::new`, the stale "canonical/fixed/direct facts" reason, the slice/index pairs and the 13 suppressions check out, but `ModuleBoundaryPublication` shares 7 parameters with `publish_compiled_module` directly and derives its other 3 fields from `compiled`, so the "10 of the same values" wording was corrected.

#### Evidence

- `BoundaryCompilationContext` exists "instead of relying on a long positional argument list whose order can drift" (`compilation/canonical.rs:104-107`), but its `new` takes 13 positional arguments (`:138-152`). They include adjacent same-typed `Vec<BuildConfigContractFact>` values (`canonical_source_facts`, then after two other arguments `direct_project_facts`). The `too_many_arguments` reason still lists "canonical/fixed/direct facts" (`:136`), although no fixed-facts parameter exists. Four callers pass values like `BuildConfigInputSet::new()`, `config_globals.clone()`, `Vec::new()` and `None` by position (`compilation.rs:2755-2769`, `:2862-2876`, `:3479-3493`; `single_file.rs:656-670`).
- `DirectoryModuleCompileContext::new` takes 8 positional arguments, including the slice-and-index pairs `provider_bindings`/`provider_binding_index` and `source_package_dependencies`/`source_package_dependency_index` (`canonical.rs:208-217`). The same four values travel as separate parameters through `compile_check_only_batches` (16 parameters, `:975-992`) and `compile_check_only_jobs_after_canonical` (`deferred_check_only.rs:64-76`). The index pair is built from the slices just before each use (`canonical.rs:1256-1258`, `deferred_check_only.rs:91-93`, `single_file.rs:681-685`).
- `publish_compiled_module` takes 16 positional arguments (`compilation.rs:167-184`). The function it calls already takes a named-field input struct, `ModuleBoundaryPublication` (`:98-110`), which repeats 7 of these parameters directly and derives its other 3 fields from `compiled`. Its one production caller (`canonical.rs:1372-1389`) passes `outcome.string_table_base_len` and `outcome.path_base_len`, two adjacent `usize` values, by position.
- The area carries 13 `clippy::too_many_arguments` suppressions.

#### Counter-explanation tested

- *Each suppression is documented, as the style guide requires.* Documentation makes a suppression acceptable when the list is unavoidable. Here the named types already exist (`BoundaryCompilationContext`, `ModuleBoundaryPublication`), so the list can be avoided.
- *Struct literals would need fields visible outside `canonical.rs`.* `pub(super)` fields, or one input struct with named fields passed to `new`, keep visibility inside `compilation`.

#### Violated contract or cost

Style guide > `Code style and organisation`: "Prefer context structs for state with a shared purpose and lifetime when they simplify genuinely repetitive parameter lists". Style guide > `Refactor moves`: "replace long parameter lists with context/input structs where useful". Same-typed positional arguments (two fact vectors, two `usize` bases, two index maps) can be swapped silently, and one suppression reason is already stale.

#### Root owner

`src/build_system/create_project_modules/compilation/canonical.rs` and `compilation.rs`.

#### Suggested correction

Non-authorising. Construct `BoundaryCompilationContext` with named fields, or add `for_package` and `for_project` constructors that supply the empty defaults. Group the provider slices and their indexes into one `BoundaryProviderEdges` value built once per boundary. Give `publish_compiled_module` a named input struct that embeds or extends `ModuleBoundaryPublication`.

#### Fix scope and preserved invariants

`canonical.rs`, `deferred_check_only.rs`, `single_file.rs` and `compilation.rs`. Preserve lifetimes and borrow scopes (the immutable boundary context against mutable string and path owners), index construction once per boundary, and publication atomicity.

#### Required validation

`cargo check`, `cargo clippy` with the suppressions removed where they become unnecessary, and the compilation and check-only tests.

#### Linked findings

F03, AUD-0061-F03 (the always-empty fixed facts lane that the stale reason refers to).

### AUD-0062-F05: Long crate paths are spelled inline throughout the area, and rustfmt leaves several of them as single over-long lines

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction - the inline `CompilerStage` path counts (13, 10, 5, 4) and the other cited inline paths are accurate, but the listed long lines run from about 138 to 268 characters, not 180 to 250; the cost wording was corrected.

#### Evidence

- `crate::compiler_frontend::compiler_messages::CompilerStage::ProjectBuildAssembly` is written inline 13 times in `module_artifact_store.rs` (for example `:170`, `:179`, `:197`, `:308`, `:437`, `:564`), 10 times in `compilation/single_file.rs` (for example `:136`, `:252`, `:289`, `:856`), 5 times in `config_boundary.rs` (`:250`, `:332`, `:650`, `:659`, `:765`) and 4 times in `generated_store.rs` (`:55`, `:62`, `:68`, `:142`). `compilation.rs`, `canonical.rs` and `compiled_boundary.rs` import `CompilerStage` at module scope.
- Several such lines are left unwrapped, for example `single_file.rs:289` (an `Err(PreparedFailure::Infrastructure(InfrastructureFailure::internal(crate::..., "...").into()).into())` chain on one line), `single_file.rs:856`, `:883`, `:889`, `:897`, `generated_store.rs:55`, `:62`, `:68`, `:142` and `config_boundary.rs:332`.
- Other inline paths name types the file already imports or could import: `crate::compiler_frontend::semantic_identity::ModuleRootRole::Normal | ..::Support` (`compilation.rs:1023-1024`, where `ModuleRootRole` is imported at `:40`); `rustc_hash::FxHashMap` (`canonical.rs:982`, `:984`, where `FxHashMap` is imported at `:51`); `crate::compiler_frontend::compiler_messages::DiagnosticSeverity::Error` (`canonical.rs:1170`, `:1176`); `crate::compiler_frontend::symbols::path_interner::PathInternError::TableFull` (`compilation.rs:200`); `std::collections::BinaryHeap<std::cmp::Reverse<..>>` (`compilation.rs:1365-1366`); `crate::compiler_frontend::build_config::{FoldedConfigProjectFieldDependency, ConfigResolutionRecord}` in signatures (`config_boundary.rs:361`, `:380`).

#### Counter-explanation tested

- *Qualified paths can show ownership locally.* The style guide allows "short qualified paths" for that purpose. These are full crate paths for one enum variant used dozens of times, and the files that import `CompilerStage` read no less clearly.
- *rustfmt owns layout.* rustfmt gives up on some long lines (string literals and nested calls inside `ok_or_else` closures). Importing the long path brings those lines back within width, and rustfmt then formats them.

#### Violated contract or cost

Style guide > `Imports`: "Import long paths at module scope, including types used only in signatures." Lines of about 138 to 268 characters break side-by-side review, and inconsistency between sibling files makes readers check whether two spellings name the same item.

#### Root owner

The four files named above, plus the listed lines in `compilation.rs` and `canonical.rs`.

#### Suggested correction

Non-authorising. Import `CompilerStage` (and the other listed types) at module scope in each file, use the imported names, and rerun `cargo fmt`.

#### Fix scope and preserved invariants

Mechanical import and formatting changes only. No behaviour or message text changes.

#### Required validation

`cargo fmt --check`, `cargo clippy` and `cargo check` with and without `timers`, `boracle` and `data_layout_memory_probe`.

#### Linked findings

AUD-0054-F02 (the same pattern in `module_compilation`), AUD-0042-F08 (in `build.rs`).

## Checked and clean

- `generated_store.rs`: one store with `preflight`, `reserve_commit` and `commit` as named steps, a clear header and narrow visibility. The only style issue is the inline path in F05.
- `module_artifact_store.rs`: `ProviderSlot` is a meaningful four-state enum, `publication_surface_mismatch` and `optional_surface_mismatch` name one check each, and the materialisation index types are documented. Apart from F05, the two-lane check is a Redundancy finding (AUD-0061-F05), not a presentation issue.
- `compiled_boundary.rs` types: `SchedulingCutoff`, `ProjectDiagnosticBudget`, `BlockedProvider`, `CompiledModuleRef` and `PackageBoundaryId` are small named types with documented intent. `validate_invariants` is long (about 200 lines) but is one coherent proof grouped by lane, with landmark comments.
- `canonical::compile_module_waves_in_premerge_lane`: reads as named steps (indexes, readiness classification, admission, publication, check-only, boundary seal) with comments at each admission point. The labelled `'waves` break is explained.
- `check_only_remaining_allowance` returns `Option<Option<NonZeroU32>>`. The nesting is documented at the function and has one caller, so it was accepted rather than filed.
- `config_boundary::build_config_resolution_failure`: a long branch chain, but each branch builds one typed diagnostic family, and it is the single owner of that mapping.
- Diagnostic lanes: user failures go through typed family constructors (`project_config::*`, `token_lexical::*`, `imports::*`), operational failures through `InfrastructureFailure`, and proven invariants through `compiler_bug!`. The two-lane surface check is filed under AUD-0061-F05.
- Naming: no `ctx`, `ty` or `expr` abbreviations outside tiny scopes. Function names describe their stage.

## Limitations

- Static inspection only. `rustfmt` and `clippy` were not run, so line-width observations come from the committed text.
- Materialisation and const-publication code (materialisation seeding, generic and const row preflight, cross-lane uniqueness in `ProjectFrontendCompilation::new`) and Boracle-only lanes were read as caller evidence only, under the sweep exclusions.
- Comment accuracy is not a Style finding. Stale comments seen in passing are passed to the coordinator as incidental leads.
- The `data_layout_memory_probe` metric field list in `compiled_boundary.rs:1306-1560` was skimmed only.
- Coverage is `partial` because of these exclusions. Every other function in the listed files was read for this kind.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited `path:line` for F01-F05 against the current tree (production source unchanged from `4d054da6`), counted parameters, suppressions, inline paths and line widths, checked every caller of the reshaped APIs, and checked `docs/bug-reports.md`, open and closed audit reports and active plans for duplicates.
- Result: 2 confirmed (F01, F03), 3 confirmed with correction (F02 closure size, F04 `ModuleBoundaryPublication` overlap, F05 line-width range), 0 rejected.
- Limitation: static verification only. No build, `rustfmt`, `clippy` or test was run.
