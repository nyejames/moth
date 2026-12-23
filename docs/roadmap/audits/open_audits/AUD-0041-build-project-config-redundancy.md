# AUD-0041: Build entry and project config redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `build.project_config` - build orchestration entry and project configuration: top-level `src/build_system/*.rs` (`build.rs`, `backend_build_context.rs`, `build_profile.rs`, `resource_unions.rs`, `path_validation.rs`, `project_config.rs`, `utils.rs`, `mod.rs`) and `src/build_system/project_config/**`. Excludes `create_project_modules/`, `output/` and tests (caller evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Every production file in the area was read in full. Const-execution limit application in validation.rs (const_work_limit / const_memory_limit_mb arms and validate_positive_const_limit) was read but excluded from findings by the sweep's const exclusion, so coverage is recorded as partial. Caller claims rest on whole-repo text search plus reading the named callers; no call graph tool was run.`

## What was inspected

Read in full (audited):

- `src/build_system/mod.rs`
- `src/build_system/build.rs` (all 2351 lines: failure finalisation helpers, `ProjectCompilation` assembly, entry and package link assembly, facade validation, `PackageAssembly`, backend trait, bootstrap, output payload and publication, `build_project`, `bootstrap_project_build`)
- `src/build_system/backend_build_context.rs`
- `src/build_system/build_profile.rs`
- `src/build_system/path_validation.rs`
- `src/build_system/utils.rs`
- `src/build_system/resource_unions.rs`
- `src/build_system/project_config.rs`
- `src/build_system/project_config/validation.rs`

Read as caller or context evidence (not audited):

- `src/projects/check.rs` (`normalize_entry_path`), `src/projects/boracle.rs` (`compile_boracle_input`), `src/benchmarking/frontend.rs` (path validation block), `src/projects/dev_server/server.rs` (entry path resolution)
- `src/builder/host_requirements.rs` and `src/builder/compiled_project.rs` (`PackageAssembly` consumers, by search)
- `src/build_system/tests/create_project_modules_tests.rs` (`project_config_failure_result`)
- `src/builder_surface/definition.rs` (`compiler_project_record_schema`)
- `src/projects/html_project/resource_output_plan.rs` (resource span collection)
- `tests/cases/config_plain_package_folders_rejected/`
- Whole-repo searches for every helper named in the findings and for callers of `utils.rs`, `path_validation.rs`, `BackendBuildContext`, `BuildProfile::from_flags`, `PackageAssembly` methods, `ProjectConfigFailure`, `BootstrapFailure`, `compile_project_config_file` and `capture_from_root_string_table`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening text, `Task-reading guide`, `Architectural invariants`, `Selected command and capability surface`, `Project bootstrap` (all subsections) and `Entry and package link planning` (all subsections)
- `docs/docs/project-structure/project-config.mtf` > `Project record`, now `Project settings` (to check the retired-key and `entry_root` paths)

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `src/build_system/**` outside `create_project_modules/` is listed under `Never audited`. `build.output_publication` covers `output/**` (Correctness only).
- `docs/roadmap/open-audit-findings.md` and `docs/roadmap/completed_audits_log.md`: no earlier finding on this area. AUD-0037/0038 (HTML project builder) and AUD-0043/0044 (Stage 0 discovery) are adjacent concurrent runs.
- `docs/bug-reports.md`: no entry on build entry assembly, config bootstrap failure finalisation or config validation duplication.
- `docs/roadmap/plans/html_project_backend_wasm_final_implementation_plan.md` names package assembly identity, so `PackageAssembly` fields read only by tests are accepted deferral, not dead code (see `Checked and clean`).

## Findings

### AUD-0041-F01: Entry assembly re-implements the facade cross-module reachability walk

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the entry walk at `build.rs:424-504` and `collect_facade_reachability` at `1259-1360` share worklist, owner maps, the three resolve-and-enqueue blocks and failure lane; the only semantic difference is the facade project-context rejection at `1283-1288`.

#### Evidence

- `ProjectCompilation::from_successful_boundaries` builds each entry's linked closure inline at `src/build_system/build.rs:424-504`: a `roots_by_module` map, a `VecDeque` worklist, `collect_reachability_from_function_link_facts` per module, then three blocks that resolve `reachable_cross_module_functions` (445-461), `reachable_module_private_functions` (463-479) and `reachable_generated_functions` (481-501) through the execution owner maps, insert the provider root and enqueue the provider module.
- `collect_facade_reachability` at `src/build_system/build.rs:1259-1360` performs the same worklist with the same three resolution blocks (1290-1309, 1311-1332, 1334-1354), the same owner maps, the same `generated_owner_for` boundary rule and the same `InfrastructureFailure::internal` messages, differing only in the label prefix.
- The only semantic difference is the facade check at 1283-1288, which rejects `first_project_context_function` with `ProjectContextEscapeReason::ReachableExecutable`. Entry closures may reach project-context code, so the entry copy omits it. The facade copy also sorts its initial pending set (1266-1268); the entry copy starts from one root.
- `PackageAssembly::selected_export_call_sources` documents at `src/build_system/build.rs:1601-1602` that "`collect_facade_reachability` is the one cross-module walk; this call only changes its roots", which is false while the entry copy exists.
- Within each copy, the "resolve owner, insert root, enqueue on first insert" step is written three times, so the area holds six instances of one operation.

#### Counter-explanation tested

Entry and facade closures could be distinct contracts: entries activate dormant start work while facades close over exported surfaces. That difference lives in root seeding (start function versus export bindings) and the project-context policy, both outside the walk. The traversal, owner resolution, boundary-local generated lookup and failure lane are identical. A shared walk with an explicit project-context policy keeps both contracts. Ordering is not a reason either: both copies insert into a hash map keyed by module ref and sort later (`linked_modules.sort_by_key` at 522 and 1043).

#### Violated contract or cost

`AGENTS.md` "Keep one owner for each fact and rule" and the Redundancy checklist's duplicated traversal rule. A change to link-fact traversal (a new reachable-function category, a changed owner lookup or boundary rule) must be made in two places, and the code already documents a single-walk invariant that does not hold. Drift would silently change entry versus package reachability, which feeds resource unions, external imports and target validation roots.

#### Root owner

`src/build_system/build.rs`, `collect_facade_reachability`.

#### Suggested correction

Non-authorising. Generalise `collect_facade_reachability` into one cross-module reachability walk taking the seeded roots and an explicit project-context policy (for example an enum `ProjectContextPolicy::{Allow, RejectAsFacadeEscape}`), and call it from entry assembly with the start-function root. Fold the three per-category resolve-and-enqueue blocks into one local step. Correct the `selected_export_call_sources` comment if it remains.

#### Fix scope and preserved invariants

Build entry and package link assembly only. Preserve entry activation of project-context code, facade `ProjectContextEscape` diagnostics and spans, boundary-local generated lookup, deterministic `linked_modules` ordering, error lanes and messages, resource-union first-seen order and external import selection.

#### Required validation

`src/build_system/tests/` entry, package-materialisation, public export route and profile parity tests; facade project-context escape cases under `tests/cases/`; HTML entry builds with generated sidecars and source packages.

#### Linked findings

AUD-0041-F07 (owner maps rebuilt for the same walk). AUD-0042-F02 (style of the enclosing function).

### AUD-0041-F02: Config bootstrap failures are finalised by two paths with divergent policies

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - config compiler failures freeze early through `finalize_compiler_diagnostic_failure` while every other config failure freezes in `BootstrapFailure::into_diagnostic_reports`, and the two disagree on a source-owner finish failure (`project_config.rs:66-77` drops the diagnosed batch, `build.rs:1808-1812` keeps it).

#### Evidence

- When config compilation itself fails, `compile_project_config_file` finalises terminally at `src/build_system/project_config.rs:490-514`: `assemble_finalized_tables`, take and `finish` the source builder, then `finalize_compiler_diagnostic_failure` (`project_config.rs:528-544`) wraps the database in `Arc`, builds a `BoundaryAccumulator` from `string_table.take_for_handoff()`, appends the batch or infrastructure errors and calls `finish(InstallMode::Frozen)`. It returns `ProjectConfigFailure::Diagnosed` or `::Infrastructure`.
- Every other config failure returns `ProjectConfigFailure::Prepared`, which `bootstrap_project_build` turns into `BootstrapFailure::Prepared { failure, string_table, project_source_builder }` (`src/build_system/build.rs:2309-2315`). `BootstrapFailure::into_diagnostic_reports` (`build.rs:1790-1823`) then runs the same sequence: accumulator from the root string table, `assemble_finalized_tables().and_then(finish)`, `Arc`, `append_prepared_failure` (whose body at `build.rs:92-105` is the same match as `finalize_compiler_diagnostic_failure`), `finish(InstallMode::Frozen)`.
- The two paths disagree when the source owner fails to finish. `append_config_source_finalization_failure` (`project_config.rs:66-77`) discards a diagnosed batch and keeps only the infrastructure error. `into_diagnostic_reports` keeps the diagnosed batch without a source database and appends the infrastructure error (`build.rs:1808-1812`).
- `ProjectConfigFailure::{Diagnosed, Infrastructure}` and `BootstrapFailure::{Diagnosed, Infrastructure}` exist only to carry this early finalisation (`project_config.rs:54-58`, `build.rs:1779-1788`, `build.rs:2316-2321`). A third copy of the `Prepared` finalisation lives in the test helper `project_config_failure_result` (`src/build_system/tests/create_project_modules_tests.rs:218-240`).

#### Counter-explanation tested

The comment at `project_config.rs:469-471` says compiler diagnostics are "terminal immediately" while build-owned failures return the owner to bootstrap. Nothing after config compilation consumes the owner on either failure path, because bootstrap returns at once in both cases. Both paths need the same finished source database and root string table, and `BootstrapFailure::Prepared` already carries both. No later stage distinguishes a compiler-diagnosed config from a build-diagnosed one. The divergent finish-failure behaviour reads as drift rather than a deliberate rule, since neither path documents why a config diagnostic should be dropped or kept.

#### Violated contract or cost

`AGENTS.md` "Keep one current implementation path" and the data-layout rule that one boundary freezes reports once. Two report-freezing owners for one bootstrap boundary carry two failure enums with extra variants, three copies of the finish-and-freeze sequence and an observable policy split for the same infrastructure event.

#### Root owner

Bootstrap failure finalisation in `src/build_system/build.rs` (`BootstrapFailure::into_diagnostic_reports`). `project_config.rs` should return its prepared failure and the live owner.

#### Suggested correction

Non-authorising. Return config compiler failures as `ProjectConfigFailure::Prepared` with the source owner left in place, delete `finalize_compiler_diagnostic_failure` and the `Diagnosed`/`Infrastructure` variants on both enums if no other producer remains, and choose one documented policy for a source-owner finish failure (keep or drop the diagnosed batch). The test helper then needs only its `Prepared` arm.

#### Fix scope and preserved invariants

`project_config.rs`, `BootstrapFailure` and their test helpers. Preserve config diagnostic identity, source spans and rendering, the `SourceDatabase` last-use and freeze contract, infrastructure error ordering and the string-table handoff.

#### Required validation

Config failure tests in `src/build_system/tests/create_project_modules_config_tests.rs`, `create_project_modules_tests.rs` and `provider_sources_tests.rs`; `tests/cases/config_*` failure cases; a targeted test for a config compiler diagnostic followed by source finalisation failure once a policy is chosen.

#### Linked findings

AUD-0041-F05 (the same freeze sequence duplicated for output failures).

### AUD-0041-F03: The no-config defaults path duplicates the authored-config section policy

- State: `closed`
- Kind: `Redundancy`
- Resolution: direct config settings replaced the section records and deleted both functions. `apply_config_settings` in `src/build_system/project_config/validation.rs` now applies settings, defaults and required checks for an authored config and for no config. The flat setting namespace in `src/builder_surface/config_schema.rs` rejects a second output-root owner at registration.
- Verification: confirmed (2026-12, independent verifier) - `apply_defaults_without_config` re-applies the single-owner, omitted-default and missing-required rules of `validate_and_apply_config_declarations` with an interleaved diagnostic order.

#### Evidence

- `validate_and_apply_config_declarations` (`src/build_system/project_config/validation.rs:68-207`) checks `ensure_single_output_root_owner` (88-89), applies `apply_omitted_section_defaults` to each non-required, non-authored section (107-121) and pushes `MissingActiveBuilderSection` for each required, non-authored section (123-133).
- `apply_defaults_without_config` (`validation.rs:1329-1366`) repeats the same three rules for the case where no section is authored: `ensure_single_output_root_owner` (1334-1335), `MissingActiveBuilderSection` for required sections (1339-1347) and `apply_omitted_section_defaults` for the rest (1350-1358), building its own `SchemaFieldIndexes` per section.
- With an empty declaration list, the authored path's section handling yields the same applied defaults and diagnostics. The only difference is diagnostic order: the authored path emits default failures for every section before missing-required diagnostics, while the no-config path interleaves them in section order.

#### Counter-explanation tested

The build design forbids synthesising a config source, span or input declaration when `@config.moth` is absent, so calling the authored entry point with a fabricated `CompiledConfigSource` would be wrong. That rules out one way to share the code, not the sharing itself. The section policy (defaults for omitted optional sections, errors for omitted required ones, a single output-root owner) is one rule that only needs the set of authored section names, which is empty without a config.

#### Violated contract or cost

The design's rule that an absent config "applies validated builder defaults" equal to an empty authored config is implemented twice. A change to section defaulting, required-section policy or output-root ownership must be kept in step across both copies, and the copies already differ in diagnostic order.

#### Root owner

`src/build_system/project_config/validation.rs`.

#### Suggested correction

Non-authorising. Extract one section-policy step taking the authored section-name set and the prebuilt section indexes, used by both entry points. Decide on one diagnostic order.

#### Fix scope and preserved invariants

Config validation only. Preserve the no-synthesised-source rule, schema default validation, required-section diagnostics, output-root single ownership and the applied `Config` state.

#### Required validation

`src/build_system/project_config/tests/validation_tests.rs` default and required-section tests; directory builds with and without `@config.moth` under `tests/cases/`.

#### Linked findings

None.

### AUD-0041-F04: Retired flat-key and `entry_root` migration rejections persist as special cases

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `is_retired_flat_config_key` rejects helper names that `build-system-design.md` (`Self-contained @config.moth`) allows as private helpers, the `entry_root` arm exists only under the `Preserve` project schema, and no plan owns either as a named migration bridge.
- Resolution: the closed compiler project schema rejects `entry_root` through the shared unknown-field diagnostic before applying the record. All four retired spellings can serve as private constants, and the compiler still rejects ordinary runtime declarations in config files. Focused config tests cover each behaviour.

#### Evidence

- `is_retired_flat_config_key` (`src/build_system/project_config/validation.rs:1548-1553`) names `dev_folder`, `output_folder`, `package_folders` and `project_name`. `validate_and_apply_config_declarations` rejects a top-level constant with one of those names as `UnknownKey` (`validation.rs:189-197`), although the next line states that unregistered top-level constants are private folding helpers of any shape (199).
- `apply_project_record_fields` special-cases a `project.entry_root` field (`validation.rs:308-320`) with migration guidance: "remove entry_root: the selected project directory is now the source root".
- The build design allows "earlier private helper constants" in `@config.moth` with no reserved helper names (`Project bootstrap > Self-contained @config.moth`), and states only that "There is no `entry_root`" (`Project record`). The canonical project reference says the record's settings schema is closed and arbitrary fields are rejected (`docs/docs/project-structure/project-config.mtf` > `Project record`).
- The `entry_root` arm is reachable only because the project schema uses `UnknownFieldPolicy::Preserve` (`src/builder_surface/definition.rs:291`). Under the documented closed record it would be an ordinary unknown field.
- The only user-visible case found, `tests/cases/config_plain_package_folders_rejected`, writes `package_folders = {"lib"}`. That is also a runtime declaration, which config rejects anyway, so it may not depend on the retired-key list. This was not executed.

#### Counter-explanation tested

These branches give users of the old flat config a precise migration message. `AGENTS.md` and the style guide reject compatibility paths in pre-release Moth, and no accepted plan owns these as a named migration bridge with a deletion point. The retired-name list also changes accepted semantics: a private helper named `project_name` is valid source under the build design but is rejected here.

#### Violated contract or cost

Pre-release no-compatibility policy, and the Redundancy checklist item "Can a removed feature take its ... validators, diagnostic reasons, fixtures and documentation branches with it?". Each retired spelling is a permanent special case in the validator, and one of them narrows the accepted helper namespace.

#### Root owner

`src/build_system/project_config/validation.rs`. The `entry_root` arm depends on the project schema policy in `src/builder_surface/definition.rs`.

#### Suggested correction

Non-authorising. Delete `is_retired_flat_config_key` and its branch. Remove the `entry_root` arm together with resolving the open-versus-closed project record conflict (see the incidental lead in the coordinator message), so that `entry_root` is rejected by the generic closed-record rule. Re-check `config_plain_package_folders_rejected` for its actual cause.

#### Fix scope and preserved invariants

Config validation only. Preserve rejection of runtime declarations, unknown project fields as the canonical reference defines them, and diagnostic codes for real errors.

#### Required validation

`validation_tests.rs` unknown-key and project-record tests; `tests/cases/config_*` rejection cases; a helper-constant case using a formerly retired name.

#### Linked findings

None. Depends on triage of the project record open/closed conflict lead.

### AUD-0041-F05: `BuildResult::finish_output` repeats `finalize_backend_failure`

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the `Err` arm of `finish_output` (`build.rs:1947-1961`) performs the same discard, append, attach and freeze steps as `finalize_backend_failure`; `BuildResult` has no `Drop` impl blocking the partial move.
- Resolution: late output failures now use `finalize_backend_failure`. The shared path discards successful warnings, carries the authored source owner and freezes the same diagnostic or infrastructure result.

#### Evidence

- `finalize_backend_failure` (`src/build_system/build.rs:107-122`) discards successful warnings, calls `append_prepared_failure` with a clone of the project source database, sets that database on the accumulator and calls `finish(InstallMode::Frozen)`.
- The `Err` arm of `BuildResult::finish_output` (`build.rs:1947-1961`) performs the same four steps on `self.warning_accumulator` and `self.source_database`, then maps the result to `CompilationOutcome::Diagnosed`.

#### Counter-explanation tested

`finish_output` takes `self` by value but returns `Self` only on success, so the failure arm can move `warning_accumulator` and `source_database` out. `BuildResult` has no `Drop` impl preventing the partial move. The steps and their order are identical, so no lifecycle distinction is lost.

#### Violated contract or cost

Two copies of the build-boundary failure freeze sequence. A change to warning discard, source attachment or freeze mode must be made twice. This is low cost, and it shares a root with F02 (no single bootstrap/build failure freeze owner).

#### Root owner

`src/build_system/build.rs`, `finalize_backend_failure`.

#### Suggested correction

Non-authorising. Call `finalize_backend_failure(failure, self.warning_accumulator, self.source_database).map(CompilationOutcome::Diagnosed)` from the failure arm.

#### Fix scope and preserved invariants

`build.rs` only. Preserve late output failure reports, warning discard and source-database attachment.

#### Required validation

`src/build_system/tests/build_cleanup_tests.rs` and output-failure command tests.

#### Linked findings

AUD-0041-F02.

### AUD-0041-F06: Thin twins and forwarders in config value validation

- State: `closed`
- Resolution: Removed the spanless validation and shape-reporting forwarders. Callers now supply their authored span or explicitly pass no span, and call the typed config diagnostic constructor directly.
- Remediation verification: Independent review confirmed authored and default span handling, recursive policy and the typed diagnostic payloads. Pinned formatting, 62 project-config Rust tests, 69 config integration executions, the exact config-output diagnostic aggregation case and the documentation release build (95 files) passed.
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - `validate_value`, `push_shape_failure` and `config_diagnostic` forward as described; corrected the doc attribution, since the "span-aware twin" wording is on `push_spanned_shape_failure` (`validation.rs:699`), not on `push_shape_failure`.

#### Evidence

- `validate_value` (`src/build_system/project_config/validation.rs:723-732`) only calls `validate_value_with_span(..., None)`. It has one production caller (`validate_field_default`, 1050) and one test caller (`tests/validation_tests.rs:179`).
- `push_shape_failure` (`validation.rs:1073-1084`) is `push_spanned_shape_failure(..., None)` (`703-715` computes `field_span.or(diagnostics.span)`). The doc on `push_spanned_shape_failure` (`validation.rs:699`) calls itself the "span-aware twin" of this helper. It has one production caller (1065) and one test caller (`tests/validation_tests.rs:184`).
- `config_diagnostic` (`validation.rs:1314-1320`) forwards its three arguments unchanged to `project_config::invalid_config_reason`, while the same file also calls `project_config::invalid_config_reason` directly (1533, 1562). So readers meet two names for one constructor.

#### Counter-explanation tested

The twins could document that schema defaults have no authored span. Passing `None` at the single call site says the same thing, and the existing doc comments already explain the `None` case. `config_diagnostic` could be a deliberate local shorthand, but the file does not use it consistently.

#### Violated contract or cost

`AGENTS.md` "Avoid wrapper types, forwarding helpers ... whose main effect is another navigation step". Each twin pair doubles the API a maintainer must check when changing span policy. This is low cost.

#### Root owner

`src/build_system/project_config/validation.rs`.

#### Suggested correction

Non-authorising. Rename `validate_value_with_span` to `validate_value` and pass `None` at the default call site and in tests. Do the same for the shape-failure pair. Use one spelling of the config diagnostic constructor throughout the file.

#### Fix scope and preserved invariants

Local to `validation.rs` and its tests. Preserve diagnostic spans (authored field span, then declaration span), reasons and ordering.

#### Required validation

`src/build_system/project_config/tests/validation_tests.rs`.

#### Linked findings

None.

### AUD-0041-F07: Execution owner maps are discarded after assembly and rebuilt for native requirements

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `build_execution_owner_maps` runs in construction (`build.rs:301`) and again in `selected_export_call_sources` (`:1617`) over the same retained boundaries; no speedup is claimed.

#### Evidence

- `from_successful_boundaries` builds `ExecutionOwnerMaps` with `build_execution_owner_maps` (`src/build_system/build.rs:301`), uses it for entry and package assembly, and does not store it in `ProjectCompilation` (`build.rs:576-588`).
- `PackageAssembly::selected_export_call_sources` rebuilds the same maps from the same retained boundaries (`build.rs:1617`) before running `collect_facade_reachability`. Its production caller is `src/builder/host_requirements.rs:96`.
- The maps are a pure function of the immutable `project` and `source_packages` boundaries that `ProjectCompilation` already owns.

#### Counter-explanation tested

Retaining the maps costs memory for builds that never request native requirements, and rebuilding happens once per native build. That is a legitimate trade-off, so this is filed as unmeasured structural cleanup with no speedup claimed. The rebuild still re-runs duplicate-origin validation that construction already proved, and gives a second producer for one derived index.

#### Violated contract or cost

The Redundancy checklist item on a consumer repeating a traversal because the owner does not publish the fact. Two producers of the same derived index must stay equivalent. No performance improvement is claimed.

#### Root owner

`ProjectCompilation` in `src/build_system/build.rs`.

#### Suggested correction

Non-authorising. Either retain `ExecutionOwnerMaps` on `ProjectCompilation` and borrow it in `selected_export_call_sources`, or record why rebuilding on demand is preferred.

#### Fix scope and preserved invariants

`build.rs` only. Preserve deterministic reachability, owner validation and native requirement output.

#### Required validation

Builder SDK host-requirement tests and native package build tests.

#### Linked findings

AUD-0041-F01.

### AUD-0041-F08: Empty entry-path defaulting is copied at three `check_if_valid_path` callers

- State: `closed`
- Kind: `Redundancy`
- Resolution: Check, Boracle and frontend benchmarking share the blank-path default at the path-validation boundary. Dev resolves its working directory before canonicalisation. The filesystem validator reports missing paths using the supplied nonblank spelling.
- Verification: confirmed (2026-12, independent verifier) - the identical empty-path defaulting sits at `check.rs:270-272`, `boracle.rs:70` and `benchmarking/frontend.rs:631`, while `build_project` and the dev server diverge.

#### Evidence

- `src/projects/check.rs:270-272` (`normalize_entry_path`), `src/projects/boracle.rs:70` and `src/benchmarking/frontend.rs:631` each apply `if path.trim().is_empty() { "." } else { path }` immediately before `check_if_valid_path` (`src/build_system/path_validation.rs:11-30`).
- `build_project` (`src/build_system/build.rs:2118`) calls `check_if_valid_path` without this defaulting. `src/projects/dev_server/server.rs:195-204` substitutes `current_dir()` instead.

#### Counter-explanation tested

Each command may own its empty-path policy, and the dev server deliberately resolves the current directory. The three copies are byte-identical, though, and serve the same "empty means the selected current directory" rule. The differing `build` and `dev` behaviour is undocumented, so the copies do not obviously encode distinct contracts.

#### Violated contract or cost

One command-input rule kept at three callers of one owner helper, with two further callers diverging silently. This is low cost, but an empty-path policy change has no single owner.

#### Root owner

`src/build_system/path_validation.rs` (the shared entry-path validator).

#### Suggested correction

Non-authorising. Give `path_validation.rs` one named entry-path normalisation used by check, boracle and the frontend benchmark, and decide explicitly whether `build` and `dev` share it. Moving it into `build_project` would change `build` behaviour for an empty path, so that needs a deliberate decision.

#### Fix scope and preserved invariants

Path validation and its callers. Preserve existing check/boracle/benchmark behaviour and missing-path infrastructure failures.

#### Required validation

`src/projects/dev_server/tests/mod_tests.rs` path validation tests, check tests and benchmark path validation tests.

#### Linked findings

None.

## Checked and clean

- `build_profile.rs`: `BuildProfile::from_flags` is the single profile selector (`build.rs:2117`, plus tests). No second derivation from `Flag::Release` was found in the area.
- `backend_build_context.rs`: a narrow capability wrapper over `BoundaryAccumulator` that restricts backends to identity lookup and diagnostic interning. It earns its place by narrowing access, so it is not a forwarder.
- `resource_unions.rs`: one origin-union owner used by entry and package assembly. Its folded-value and template walk is the only resource-origin walk over public folded values in the build system. Executable, const-fragment and exported-value owners stay separate, as its header claims.
- `build_module_owner_by_origin` (`build.rs:1393-1456`): the project and source-package loops look alike but differ in module-ref construction and diagnostic text. Kept local as short, explicit repetition.
- `boundary_module_at` / `boundary_interface_at` / `generated_owner_for`: distinct lookups with distinct lanes. Lane style is covered by AUD-0042.
- `validate_frontend_facade_boundaries` versus `from_successful_boundaries`: check and build run on separate paths, and both reuse the same facade validators. Not a duplicate on any single run.
- `PackageAssembly` fields read only by tests (`resource_union`, `selected_modules`, `linked_modules`, `facade_module_ref`, `facade_reachability`): accepted package-assembly design (`Entry and package link planning > Package assembly`) with active HTML-Wasm plan work. Treated as accepted deferral, not dead code. The `allow(dead_code)` reason text ("reserved for the HTML project backend") is partly stale now that `src/builder/host_requirements.rs` consumes `facade_interface` and `selected_export_call_sources`. That is a Comments-kind lead, not filed here.
- `utils.rs` helpers all have live callers (`output/writer.rs`, `output/manifest.rs`, `output/orchestrator.rs`, `create_project_modules/resource_inputs.rs`, `projects/html_project/path_policy.rs`, `external_js/runtime_glue/paths.rs`). Placement is covered by AUD-0042.
- `path_validation.rs`: one validator shared by build, check, dev, boracle and benchmarking. The integration-runner `path_validation` module is an unrelated test-harness relative-path checker.
- `ensure_single_output_root_owner` being called from both config entry points is part of F03, not a separate duplicate.
- `reset_project_config_state` and `clear_config_source_id`: each config path resets once. `clear_config_source_id` runs twice on the authored-config path (`project_config.rs:128`, `338`), which is harmless idempotent repetition, recorded here rather than filed.

## Limitations

- No builds or tests were run. Behavioural-equivalence claims (F01, F03, F05) are from static reading.
- Const-execution limit application in `validation.rs` was excluded from findings by the sweep's const exclusion.
- `src/build_system/test_support.rs` and `src/build_system/project_config/tests/validation_tests.rs` were used as caller evidence only and not audited for redundancy.
- `src/projects/settings.rs` (`Config`, `BuilderSettings`) is outside the area and was not audited, though config application writes to it.
- MON grammar and `crates/moth-mon` are excluded. No MON-reading path was found in this area.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: the cited ranges in `build.rs`, `project_config.rs` and `project_config/validation.rs`; the three empty-path callers, `builder_surface/definition.rs` project schema and the `config_plain_*` cases; failure-enum variant producers and consumers by repository search; `build-system-design.md` (`Project bootstrap`, `Project record`) and `project-config.mtf` for F04; `docs/bug-reports.md` and the roadmap for duplicates or owning plans (none).
- Result: 7 confirmed (F01, F02, F03, F04, F05, F07, F08), 1 confirmed with correction (F06), 0 rejected. All eight remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
