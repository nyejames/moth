# AUD-0043: Stage 0 discovery redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `build.stage0.discovery` - Stage 0 source discovery and loading in `src/build_system/create_project_modules/`: `source_discovery.rs`, `source_discovery_error.rs`, every `discovery_*.rs`, `source_tree_index.rs`, `source_loading.rs`, `source_package_discovery.rs`, `provider_sources.rs` and `project_roots.rs`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit.` Reachability claims rest on whole-repository text search (`src`, `crates`, `xtask`) plus reading every caller found. No dynamic dispatch, registration or feature gate reaches the items named below other than those cited. Git history in this checkout is squashed, so the origin of vestigial structure could not be traced.

## What was inspected

Read in full (the audited area):

- `src/build_system/create_project_modules/source_discovery.rs` (604 lines, including its inline test module as caller evidence)
- `src/build_system/create_project_modules/source_discovery_error.rs` (285)
- `src/build_system/create_project_modules/discovery_traversal.rs` (1074)
- `src/build_system/create_project_modules/discovery_finalization.rs` (634)
- `src/build_system/create_project_modules/discovery_identity_rebind.rs` (173)
- `src/build_system/create_project_modules/discovery_missing_source_load.rs` (78)
- `src/build_system/create_project_modules/discovery_owned_source.rs` (160)
- `src/build_system/create_project_modules/discovery_provider_imports.rs` (393)
- `src/build_system/create_project_modules/provider_sources.rs` (255)
- `src/build_system/create_project_modules/source_tree_index.rs` (2605)
- `src/build_system/create_project_modules/source_loading.rs` (577, including inline tests as caller evidence)
- `src/build_system/create_project_modules/source_package_discovery.rs` (190)
- `src/build_system/create_project_modules/project_roots.rs` (143)

Read as consumer or producer context, not audited:

- `src/build_system/create_project_modules/mod.rs`
- `src/build_system/create_project_modules/project_structure_diagnostics.rs` (the `capture_structure_diagnostic` owner)
- `src/build_system/create_project_modules/source_preparation.rs` lines 40-190 (`prepare_discovery_source`, `prepare_discovery_template_source`)
- `src/build_system/create_project_modules/compilation/single_file.rs` lines 400-480 (sole production caller of `collect_reachable_input_files`)
- `src/build_system/create_project_modules/module_inventory.rs` call sites of `resolve_structural_provider_reference` and `StructuralProviderAction` (around lines 290-330)
- `src/build_system/create_project_modules/module_identity.rs` (`ModuleIdentityTable::from_records`, `nearest_module_for_directory`)
- `src/compiler_frontend/paths/path_resolution.rs` (`ProjectPathResolver` fields)
- `src/compiler_frontend/instrumentation/frontend_counters.rs` (counter names only)
- Whole-repository grep for every `pub(crate)`/`pub(super)` item of the area to establish callers.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/build-system-design.md`: opening text, `Architectural invariants`, `Source indexing and source sets`, `Prepared-source orchestration` (all subsections), `Project and package topology > Module roots and entry roles`.
- `docs/compiler-design-overview.md`: opening text, `Architectural invariants`, `Compiler input and result boundary > Module compilation input`, `Frontend stages > Stage 2 > Four reference classes` and `Source-kind adapters`.
- `docs/compiler-data-layout-design.md`: `Source identity and database > SourceId` and `Private discovery finalization`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` row `build.stage0` (Performance 2026-08 AUD-0002, partial, stale). No Redundancy coverage exists for this area.
- `docs/roadmap/audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md` and its closeouts in `completed_audits_log.md`. AUD-0002-F02/F03 hoisted the string-table fork and `ProjectPathResolver` clone out of the **directory** module loop. Finding F04 below concerns a separate per-file resolver clone on the **synthetic single-file** path that AUD-0002 did not cover. F05 (comments) is unrelated to these findings.
- `docs/roadmap/open-audit-findings.md`: no open finding names this area.
- `docs/bug-reports.md`: "Repeated work in single-file namespace validation" (namespace inventory listing cost) and "Registered package roots below the project root are rediscovered as project sources" (ownership design) touch `source_tree_index.rs` but neither overlaps a finding here.
- `docs/roadmap/plans/`: no active plan targets Stage 0 discovery. The syntax-migration plan does not touch this area's ownership structure.

## Findings

### AUD-0043-F01: Structure-diagnostic capture is re-implemented eight times in `source_tree_index.rs`, with two builders for one diagnostic

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - eight sites in `source_tree_index.rs` repeat the exact body of `capture_structure_diagnostic`, the two `AliasedModuleRootFiles` builders differ only in argument ownership, and the root-marker rejection block appears twice in `discover_for_boundary`.

#### Evidence

`project_structure_diagnostics.rs:122-133` owns `capture_structure_diagnostic`, whose doc says Stage 0 structure rejections share it. `source_package_discovery.rs:128` and four helpers in `project_structure_diagnostics.rs` use it. `source_tree_index.rs` imports `project_structure_diagnostic` from the same module but never imports the capture helper. Instead it repeats the identical `take_for_handoff` + `PreparedFailure::Diagnosed(PreparedDiagnosticBatch::capture_from_bag(DiagnosticBag::from(diagnostic), table, None, None))` body at:

- `source_tree_index.rs:851-862` (`ProjectGlobalsNameReserved`, file branch)
- `source_tree_index.rs:1001-1019` (`SourceFileFolderCollision`)
- `source_tree_index.rs:1023-1038` (`ProjectGlobalsNameReserved`, folder branch, an identical diagnostic to 851-862)
- `source_tree_index.rs:1614-1633` (`aliased_module_root_files_error`)
- `source_tree_index.rs:1635-1655` (`module_root_outside_claim_error`)
- `source_tree_index.rs:1765-1785` (`module_root_not_regular_file_error`)
- `source_tree_index.rs:1792-1811` (`aliased_root_files_error`)
- `source_tree_index.rs:1846-1859` (`SourcePackageMissingRoot`)

Two of those helpers build the same diagnostic. `aliased_module_root_files_error(&Path, &Path, &Path, ..)` at `:1614` and `aliased_root_files_error(PathBuf, PathBuf, PathBuf, ..)` at `:1792` both intern three paths into `InvalidConfigReason::AliasedModuleRootFiles { first_root, second_root, target }` and capture it. They differ only in argument ownership, so the caller at `:1529-1534` clones three `PathBuf`s it already holds by reference.

Inside `discover_for_boundary`, the directory branch (`:728-746`) and the non-regular-entry branch (`:790-808`) carry the same two-step block: reject `file_name_is_invalid_module_root_marker` through `invalid_module_root_file_name_error`, then reject `file_name_is_module_root_file` through `reject_non_regular_module_root` with the same five arguments.

#### Counter-explanation tested

- *The inline copies might deliberately differ in capture policy (root table, required paths).* All eight pass `None, None` to `capture_from_bag` after `take_for_handoff`, which is exactly the helper's body. None needs a path table or the root string table.
- *`project_structure_diagnostics` might be out of reach.* It is a sibling `super::` module already imported at `source_tree_index.rs:58-61` and the helper is `pub(super)`.
- *The two aliased-root helpers might name different conflicts.* Both doc comments describe one physical file claimed by two root spellings, and both emit the same reason with the same field mapping. The within-directory and cross-module cases are distinguished only by which caller detects them, not by the payload.
- *The repeated rejection block might be clearer inline.* The two copies sit 60 lines apart in a 520-line function and must stay identical for the closed-vocabulary rule. The rule owner already extracted the single-file variant into `invalid_module_root_file_name_error` to avoid exactly this repetition.

#### Violated contract or cost

`AGENTS.md`: "Reuse existing utilities. Look before you write. Don't re-implement what's a few files over" and "Keep one owner for each fact and rule". Style guide `Returning errors`: "Centralise repeated diagnostic construction in the owning typed constructor or narrow helper instead of duplicating it across branches." Any change to Stage 0 structure capture (for example attaching a path table) needs nine coordinated edits, and one reason has two constructors that can drift.

#### Root owner

`source_tree_index.rs` (consumer), with `project_structure_diagnostics.rs` as the existing owner of structure-diagnostic capture.

#### Suggested correction

Non-authorising. Call `capture_structure_diagnostic` at the eight sites. Delete one of the two `AliasedModuleRootFiles` builders and have both callers pass borrowed paths. Consider moving the remaining reason builders that only wrap `project_structure_diagnostic` + capture into `project_structure_diagnostics.rs` beside their siblings. Extract the duplicated root-marker rejection into one local helper used by both non-file branches.

#### Fix scope and preserved invariants

`source_tree_index.rs`, optionally `project_structure_diagnostics.rs`. Preserve diagnostic codes, payload facts, first-error ordering and the infrastructure lane for damaged shipped packages.

#### Required validation

Targeted `create_project_modules` source-tree-index and structure-collision tests, then `just validate` at the next checkpoint.

#### Linked findings

None.

### AUD-0043-F02: The synthetic traversal keeps policy, outcome and result layers that each have one live shape

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `DependencyPolicy` has one variant, `DependencyPolicyAction` maps one-to-one onto `StructuralProviderAction`, both `DiscoveryWalkOutcome` variants map to `None`, the entry slice only ever holds one path and `CollectedReachableInputs` copies `ReachableTraversalOutcome` field for field.

#### Evidence

Policy layer (`discovery_traversal.rs`):

- `DependencyPolicy` (`:87-100`) is an enum with the single variant `Capable { external_imports }`. Its only method, `handle_dependency` (`:114-127`), matches that variant and forwards to `handle_provider_capable_dependency`. The one constructor is `discover_reachable_source_files` (`:549`).
- `DependencyPolicyAction { Skip, QueueLocal }` (`:79-85`) mirrors `StructuralProviderAction { Handled, ResolveSource }` (`source_discovery.rs:113-117`). `resolve_structural_provider_reference` (`:44-74`) exists only to call `handle_provider_capable_dependency` and translate one enum into the other (`:71-72`). The directory caller (`module_inventory.rs:298-320`) and the synthetic caller consume the same two-way decision.

Walk outcome layer:

- `DiscoveryWalkOutcome { Complete, PreparationFailed }` (`source_discovery.rs:143-146`) is produced at `discovery_traversal.rs:433` and `:524`, but its only consumer maps both variants to `None` (`discovery_traversal.rs:299-302`). Finalization rediscovers a preparation failure by scanning the cache (`discovery_finalization.rs:441-445`).
- `TraversalFailure { error }` (`source_discovery.rs:148-150`) is a one-field wrapper around `SourceDiscoveryError`, constructed at `discovery_traversal.rs:301` and `discovery_finalization.rs:492` and unwrapped at `discovery_finalization.rs:88-89`.

Entry and result layer:

- `discover_reachable_source_files` (`discovery_traversal.rs:537-563`) wraps one entry in `&[entry_point.to_path_buf()]` for `traverse_reachable_source_files(entry_paths: &[PathBuf], ..)` (`:237-248`). That function reads only `entry_paths[0]` for the canonical entry (`:249-261`), while seeding the queue from the whole slice (`:275-281`). No caller passes more than one entry.
- `collect_reachable_input_files` (`source_discovery.rs:261-314`) calls `discover_reachable_source_files` and copies `ReachableTraversalOutcome` (`discovery_traversal.rs:226-231`) field by field into `CollectedReachableInputs` (`source_discovery.rs:158-163`), which has the same four fields and types. Its error type `CollectReachableInputsError` (`:167-179`) exists only to be split by `into_parts` at its single production caller (`compilation/single_file.rs:435-443`).

#### Counter-explanation tested

- *`DependencyPolicy` might be an extension point for a cache-only or read-only traversal.* No second variant exists, no plan names one, and AGENTS.md rejects "speculative extension points". The enum's doc ("customizes the shared reachable-file traversal") describes a choice that no longer exists.
- *`StructuralProviderAction` might need to be distinct because it crosses into `module_inventory.rs`.* `DependencyPolicyAction` could simply be the published type. The variants map one-to-one with no lost information.
- *`DiscoveryWalkOutcome::PreparationFailed` might steer finalization.* Its value is discarded at `:299-302`. The cache scan already decides the failure path.
- *The entry slice might support multi-entry synthetic compilation.* Single-file compilation is one synthetic module by design (`build-system-design.md`, `Source indexing and source sets`), and canonicalizing only `entry_paths[0]` would be wrong for a second entry anyway.
- *`CollectReachableInputsError` might protect the finalized source owner from being dropped.* `SourceDiscoveryError::Finalized` already carries it (`source_discovery_error.rs:28-53`). The caller could match that variant directly, as `collect_reachable_input_files` itself does at `:286-292`.

#### Violated contract or cost

`AGENTS.md`: "Avoid wrapper types, forwarding helpers and context objects whose main effect is another navigation step", "Avoid speculative extension points". Style guide `Code style and organisation`: "Prefer direct data and control flow when another layer adds no invariant or ownership boundary." A reader tracing single-file discovery passes through four functions, two mirror enums and two field-identical result records to reach one BFS. Every field added to the outcome must be added in two structs and one copy site.

#### Root owner

`discovery_traversal.rs` and `source_discovery.rs`.

#### Suggested correction

Non-authorising. Delete `DependencyPolicy` and call `handle_provider_capable_dependency` with `ExternalImportDiscoveryState` directly. Return `StructuralProviderAction` from that function and delete `DependencyPolicyAction` and the translating body of `resolve_structural_provider_reference`. Make the walk return `Result<(), SourceDiscoveryError>` and pass `Option<SourceDiscoveryError>` to finalization. Take one entry path. Keep one result record and one error shape between the traversal and `single_file.rs`.

#### Fix scope and preserved invariants

`discovery_traversal.rs`, `source_discovery.rs`, `discovery_finalization.rs`, the call in `compilation/single_file.rs` and the test callers of `collect_reachable_input_files`. Preserve provider-resolution order, the final-domain source identity barrier, failure finalization with its source owner and counter emission.

#### Required validation

Synthetic single-file discovery tests (`create_project_modules_synthetic_tests`, `create_project_modules_source_discovery_tests`, `create_project_modules_discovery_tests`), single-file integration cases, then `just validate`.

#### Linked findings

AUD-0044-F05 (stale policy wording follows this structure). F03 touches the same finalization entry.

### AUD-0043-F03: `finalize_failed_discovery` re-implements `into_failure` and `discovery_finalization_error` and guards one invariant twice with opposite lanes

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `finalize_failed_discovery` re-implements `into_failure`, three sites spell out `discovery_finalization_error`, and the `get_by_canonical_path` branch at `:53-69` is dead because every `files` entry is registered at construction and the earlier sort `expect`s it.

#### Evidence

- `discovery_finalization.rs:102-132` converts the terminal `SourceDiscoveryError` by hand. It takes the string table with `take_for_handoff`, captures a `Diagnostic` through `capture_with_required_paths` with the fork's shared path table, passes `Premerge` through, wraps `Infrastructure`, and calls `compiler_bug!` on `Finalized`. That is the body of `SourceDiscoveryError::into_failure` (`source_discovery_error.rs:95-125`). A capture failure takes the same `PreparedFailure::Infrastructure` lane in both. Both results then go to `finish_discovery_source_owner`. The same file already uses the helper form for the identical job at `:431-432`.
- `:65-68`, `:96-99` and `:113-116` each spell out `finish_discovery_source_owner(PreparedFailure::Infrastructure(error.into()), source_builder)`, which is exactly `discovery_finalization_error` (`:187-195`). The rest of the file calls that helper (`:425`, `:437`, `:476`, `:506`, `:514`, `:632`).
- The same registration invariant is enforced twice with contradictory failure lanes. `:40-46` sorts `files` with `.expect("known discovery source has a final registration")`, which panics for any unregistered path. `:53-69` then checks `get_by_canonical_path(&file.path).is_none()` for the same files and returns an `InfrastructureFailure`. The second branch is unreachable because the sort has already visited every file.

#### Counter-explanation tested

- *The inline conversion might deliberately defer building the shared path table.* The lazy closure saves one `shared_table()` call on the non-diagnostic arms of a terminal error path that runs once per failed build. `admit_into_owner` and line `:431` already accept the eager form, so the file has no consistent reason to keep both.
- *The `expect` might be the intended invariant and the later branch a harmless belt-and-braces check.* AGENTS.md requires that a state not proven impossible use `InfrastructureFailure` and that a proven one use `compiler_bug!`. Keeping both means one is wrong. Either the sort should not panic, or the later branch is dead code.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule", "Fix root causes. Remove ... dead code". Style guide `No user-input panics`: an invariant-backed `expect` needs a locally evident reason it cannot fail. Here the code itself disagrees about whether it can. A change to failure capture (for example a new `SourceDiscoveryError` variant) must be repeated in `into_failure` and this copy.

#### Root owner

`discovery_finalization.rs`, with `SourceDiscoveryError::into_failure` in `source_discovery_error.rs` as the conversion owner.

#### Suggested correction

Non-authorising. Replace `:102-132` with `finish_discovery_source_owner(terminal_error.into_failure(..), source_builder)`. Use `discovery_finalization_error` at the three inline sites. Settle one lane for an unregistered retained source: sort by a fallible lookup and report `InfrastructureFailure`, or keep the panic as `compiler_bug!` with its proof and delete the later branch.

#### Fix scope and preserved invariants

`discovery_finalization.rs` only. Preserve warning dropping on infrastructure terminals, final-domain rebinding before capture and source-owner finalization on every exit.

#### Required validation

`source_discovery.rs` inline test `deferred_source_infrastructure_failure_dominates_diagnostic_in_both_orders`, synthetic discovery failure tests, `just validate`.

#### Linked findings

F02.

### AUD-0043-F04: Two identical synthetic scan wrappers deep-clone `ProjectPathResolver` per file to satisfy an `&Option` parameter

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the two scan wrappers differ only in the preparation call, and both pass `&Some(project_path_resolver.clone())` to parameters whose only use is `.as_ref()`; `ProjectPathResolver` derives `Clone` over owned paths, maps and tables.

#### Evidence

- `scan_and_cache_local_moth_source` (`discovery_traversal.rs:139-176`) and `scan_and_cache_local_moth_template_source` (`:177-214`) have identical signatures and bodies except for the one preparation call (`prepare_discovery_source` versus `prepare_discovery_template_source`). The walk dispatches between them on `SourceFileKind` (`:387-412`).
- Both pass `&Some(project_path_resolver.clone())` (`:163`, `:201`) because `prepare_discovery_source` and `prepare_discovery_template_source` take `project_path_resolver: &Option<ProjectPathResolver>` (`source_preparation.rs:52`, `:133`). Those functions only ever call `.as_ref()` on it, and these two wrappers are their only callers (whole-repository grep). `ProjectPathResolver` owns two `PathBuf`s, `PreparedSourcePackageRoots`, a `ModuleRootTable` and a `SourceFileKindRegistry` (`path_resolution.rs:47-56`), so every newly scanned synthetic `.moth`/`.mtf` source deep-copies all of them only to borrow the copy.

#### Counter-explanation tested

- *`None` might be a supported input.* Neither caller ever passes `None`, and the parameter has no other caller.
- *Two wrappers might keep kind-specific accounting separate.* Both return the same `ScannedMothSource` with the same counters. The kind is already the dispatch key.
- *AUD-0002-F03 already fixed resolver cloning.* That fix hoisted the clone out of the directory module loop. This per-file clone is on the synthetic single-file path, which AUD-0002 did not cover.
- No speedup is claimed. This is unmeasured structural cleanup: work whose result is borrowed and dropped immediately.

#### Violated contract or cost

Style guide `Copies and cloning`: "Prefer moving or borrowing before cloning." `AGENTS.md`: "Share only identical behaviour with a clear owner." The duplicate wrapper means every change to the synthetic cache contract is made twice, and the API shape forces a deep copy per scanned file.

#### Root owner

`discovery_traversal.rs` (wrappers), with the parameter shape owned by `source_preparation.rs` (`build.stage0.preparation`).

#### Suggested correction

Non-authorising. Change the two `prepare_discovery_*` parameters to `Option<&ProjectPathResolver>` or `&ProjectPathResolver`. Merge the two scan wrappers into one that takes the source kind or the preparation function.

#### Fix scope and preserved invariants

`discovery_traversal.rs` and the two signatures in `source_preparation.rs`. Preserve prepare-once caching, the byte counter and kind dispatch.

#### Required validation

Synthetic discovery tests and single-file `.mtf` integration cases. `just bench-check` only if a speedup is to be claimed.

#### Linked findings

None.

#### Resolution 2026-12-03

Synthetic Moth and template discovery borrow the original resolver and use one canonical-path cache. Each source uses its existing preparer, with Markdown still bypassing scanning. Independent source review, five targeted Stage 0 tests and an ordinary selected-file check with an MTF dependency passed. No timing improvement was measured.

### AUD-0043-F05: `SourceTreeIndex` retains two production fields that only `#[cfg(test)]` accessors read

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `unrooted_source_indices` and `stats` are stored on every index but read only by `#[cfg(test)]` accessors (`source_tree_index.rs:1417-1420`, `1435-1438`).

#### Evidence

- `SourceTreeIndex.unrooted_source_indices` (`source_tree_index.rs:511`) is built in `build_source_inventory` (`:2172`, `:2196`) and stored for every project and package boundary. Its only reader is `unrooted_source_indices()`, gated by `#[cfg(test)]` (`:1417-1420`). A whole-repository grep finds no production reader.
- `SourceTreeIndex.stats` (`:513`) is stored in every index. Its only reader is `stats()`, gated by `#[cfg(test)]` (`:1435-1438`). Production metrics are emitted from the local value through `record_discovery_metrics(&stats)` (`:1128`) before the index is constructed.
- The same file already uses the alternative for test-only facts. `module_roots()` (`:1365-1368`) derives its value under `#[cfg(test)]` instead of storing a second copy, and its doc says so.

#### Counter-explanation tested

- *Unrooted sources might be needed for check-only orphan diagnosis.* `build-system-design.md` (`Check source set`) attributes orphans to their nearest module namespace, and the check path reads owned indices, not unrooted ones. No production code reads the field.
- *`stats` might be part of index equality.* `SourceTreeIndex` derives `PartialEq`, but equality of traversal counters is not a semantic contract, and no production code compares indexes.
- *The cost is small.* It is small per index. The finding is about state maintained in production for test observation, which `AGENTS.md` and the style guide reject ("Avoid leaving ... dead code", test-only behaviour belongs in tests). It is filed at low priority.

#### Violated contract or cost

`AGENTS.md`: "Derive cheap secondary values rather than maintaining parallel state." Every index, including each registered package boundary, keeps a `Vec` and a stats record that production never reads. Tests observe a production field instead of a derived view.

#### Root owner

`source_tree_index.rs`.

#### Suggested correction

Non-authorising. Derive unrooted indices under `#[cfg(test)]` from `sources` (records whose ownership is `Unrooted`), as `module_roots()` does. Return the traversal stats from a test-only discovery entry point or assert them through the existing counter observations instead of storing them.

#### Fix scope and preserved invariants

`source_tree_index.rs` and its test files. Preserve deterministic row order and counter emission.

#### Required validation

`create_project_modules_source_tree_index_tests` and `source_tree_index_tests`.

#### Linked findings

F07.

### AUD-0043-F06: The missing-source loader duplicates its per-file read closure and re-sorts already ordered results

- State: `superseded` (2026-12). The compile-time file selection cutover deleted `discovery_missing_source_load.rs`. Discovery now reads each missing source through its text owner as the walk reaches it.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the serial and parallel loaders share an identical read closure and both re-sort input that is already ascending (production builds `input_index` from `enumerate`, and rayon's indexed `collect` preserves order).

#### Evidence

- `load_missing_sources_serial` (`discovery_missing_source_load.rs:32-53`) and `load_missing_sources_parallel` (`:55-78`) contain the same `match read_source_code(..)` closure building `MissingSourceLoadResult::Loaded`/`Failed`. They differ only in `into_iter` versus `into_par_iter`.
- Both then call `sort_by_key(missing_source_load_input_index)` (`:51`, `:75`). The only production input is built by `files.iter().enumerate().filter(..)` in `finalize_reachable_files` (`discovery_finalization.rs:457-465`), so `input_index` is already ascending. A serial `map` preserves that order. Rayon's `Vec::into_par_iter().map(..).collect::<Vec<_>>()` is an indexed collect, which also preserves input order.

#### Counter-explanation tested

- *The sort might guard determinism against worker completion order.* Indexed rayon collection is order-preserving by contract. The determinism concern applies to unindexed reductions, not to this `collect`.
- *Separate functions might keep counter attribution clear.* The counters are emitted in `load_missing_sources` (`:17-29`), not in the two bodies.
- This is low impact. It is filed because two copies of the read-result mapping must stay identical for the serial/parallel parity that the threshold tests assert.

#### Violated contract or cost

`AGENTS.md`: "Share only identical behaviour with a clear owner", "Remove ... cleanup debt". Two copies of the read classification and two no-op sorts.

#### Root owner

`discovery_missing_source_load.rs`.

#### Suggested correction

Non-authorising. Extract one `load_missing_source(MissingSourceFile) -> MissingSourceLoadResult` used by both iterators, and drop the sorts or replace them with a debug assertion of ascending input.

#### Fix scope and preserved invariants

`discovery_missing_source_load.rs`. Preserve the threshold, the counters and result order.

#### Required validation

The parallel-load threshold tests in `create_project_modules_source_discovery_tests.rs`.

#### Linked findings

AUD-0044-F02 (comments on the same threshold).

### AUD-0043-F07: `ClassifiedSource` and `SourceInventory` mirror `SourceRecord` and `SourceTreeIndex` field for field

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `ClassifiedSource` has exactly `SourceRecord`'s fields and is copied field by field in `build_source_inventory`; the report already marks the `SourceInventory` part as weak.

#### Evidence

- `ClassifiedSource` (`source_tree_index.rs:443-449`) has exactly the fields of `SourceRecord` (`:395-401`): `canonical_path`, `classification`, `supported`, `logical_identity`, `ownership`. `build_source_inventory` copies one into the other field by field (`:2199-2205`). Both are private-field structs in the same module, so `classify_owned_sources` (`:2047`) and `unrooted_classified` (`:2118`) could construct `SourceRecord` directly.
- `SourceInventory` (`:455-460`) holds four fields that `discover_for_boundary` immediately destructures into `SourceTreeIndex` (`:1147-1166`). It has no methods and no other consumer.

#### Counter-explanation tested

- *`ClassifiedSource` might mark the unsorted state before rows get positions.* A `SourceRecord` carries no position either. Its index is its slot in `sources`, assigned only by `build_source_inventory`. The type change enforces nothing the sort does not.
- *`SourceInventory` might name the result of a meaningful step.* A named return type for a four-value result is legitimate style. This part of the finding is weak on its own and is listed only for completeness. The `ClassifiedSource` mirror is the substantive part.

#### Violated contract or cost

`AGENTS.md`: "Avoid ... parallel structs". Every new source-record fact has to be added to two structs and one copy site.

#### Root owner

`source_tree_index.rs`.

#### Suggested correction

Non-authorising. Build `SourceRecord` directly during classification and delete `ClassifiedSource`. Keep or inline `SourceInventory` at the implementer's discretion.

#### Fix scope and preserved invariants

`source_tree_index.rs`. Preserve logical-identity sort order, duplicate-identity validation and the canonical-path index.

#### Required validation

Source-tree-index tests.

#### Linked findings

F05.

## Checked and clean

- **Source-load error lanes** (`source_loading.rs`). `classify_source_read_error`, `extract_source_code`, `registered_source_read_error`, `retained_source_error`, `read_registered_source` and `classify_selected_source_read` each have distinct inputs and lifecycle effects (raw `io::Error`, registered slot, retention error, slot state recording, damaged shipped boundary). All have live callers inside and outside the area (`bundle.rs`, `project_config.rs`, `compilation.rs`, `module_preparation.rs`). They are not redundant.
- **`SelectedSourceTextMap`** versus the synthetic `local_source_cache`. One serves indexed boundaries with pre-registered slots, the other provisional traversal identities. The data-layout authority requires that split (`Private discovery finalization`).
- **`BoundaryProviderSources` versus `ProviderOwnedSourceStaging`** (`provider_sources.rs`). They implement one trait for the two identity regimes (existing slot versus provisional range). The distinction is required, not duplicated.
- **`into_failure` versus `into_failure_with_root_string_table`** (`source_discovery_error.rs`). They differ in table ownership for multi-batch collision cleanup, and the caller at `compilation.rs:2277` needs the second form.
- **`discovery_identity_rebind.rs`**. One identity map serves span, diagnostic, batch and failure rebinding. `final_source_id` special-cases `COMPILATION_ROOT` even though `build_source_identity_map` seeds the same pair. That is a harmless double guard and was not filed.
- **Provider import resolution** (`discovery_provider_imports.rs`). The directory and synthetic target lanes are deliberately separate per its header. `merge_runtime_asset_membership` returns a `bool` that neither caller reads (`:146`, `:194`). That is a trivial unused return, noted but not filed.
- **`source_tree_index.rs` skip policy, directory traversal, single-file namespace inventory, registered-prefix probing and reserved-root walk**. These share `eligible_single_file_entry`, `sorted_directory_entries` and `SourceTreeSkipPolicy` rather than duplicating them. The bounded single-file walks are documented as deliberate alternatives to a second full traversal.
- **`source_package_discovery.rs` and `project_roots.rs`**. These are single-owner orchestration with no duplicated paths. `build_project_path_resolver` is a `#[cfg(test)]` wrapper in a production file. That is a test-placement question, not redundancy in production code.
- **Directory versus synthetic structural-provider resolution**. Both share `handle_provider_capable_dependency`. Only the translation layer in F02 is redundant.

## Limitations

- Static inspection only. No reachability was confirmed by execution.
- Inline `#[cfg(test)]` modules and the `src/build_system/tests/**` files were read only as caller evidence and not audited.
- Retained dependency-path and clause-kind shapes may change under the planned syntax migration. No finding depends on syntax-shape handling.
- `source_preparation.rs`, `module_inventory.rs` and `project_structure_diagnostics.rs` belong to neighbouring areas and were read only where they own a fix boundary named above.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: every cited range in `source_tree_index.rs`, `discovery_traversal.rs`, `discovery_finalization.rs`, `discovery_missing_source_load.rs`, `source_discovery.rs` and `source_discovery_error.rs`, plus the fix-boundary signatures in `source_preparation.rs`, `project_structure_diagnostics.rs` and `path_resolution.rs`; production and test callers of each named item; `docs/bug-reports.md` (the single-file namespace and registered-root entries do not overlap) and closed AUD-0002.
- Result: 7 confirmed, 0 corrected, 0 rejected. All seven remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
