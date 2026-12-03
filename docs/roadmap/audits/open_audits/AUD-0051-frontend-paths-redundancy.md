# AUD-0051: Frontend path resolution redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.paths` - `src/compiler_frontend/paths/**` path normalization, resolution, module roots, dependency resolution, compile-time path bases, file references, resource identity and module resources. `const_paths/**` path-literal tokenization is excluded.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Reachability claims rest on whole-repository text search plus tracing every constructor and caller named in each finding, not on instrumentation.

## What was inspected

Audited in full (production code):

- `src/compiler_frontend/paths/mod.rs`
- `src/compiler_frontend/paths/compile_time_paths.rs`
- `src/compiler_frontend/paths/path_normalization.rs`
- `src/compiler_frontend/paths/path_resolution.rs`
- `src/compiler_frontend/paths/dependency_resolution.rs`
- `src/compiler_frontend/paths/module_roots.rs`
- `src/compiler_frontend/paths/file_references.rs`
- `src/compiler_frontend/paths/resource_identity.rs`
- `src/compiler_frontend/paths/module_resources.rs`
- `src/compiler_frontend/paths/path_syntax.rs` (stable table API only, see Limitations)

Read as caller or neighbouring-owner evidence, not audited:

- `src/compiler_frontend/paths/const_paths/mod.rs` and `const_paths/components.rs` (component validation rules only, to establish which spellings can reach the resolver)
- `src/compiler_frontend/paths/tests/path_resolution_tests.rs` (relative-path, `..` and base-kind tests), `tests/file_reference_tests.rs` (selected)
- `src/compiler_frontend/headers/dependency_paths.rs`, `headers/file_dependency_clauses.rs` (clause validation), `headers/qualified_references.rs` (occurrence validation), `headers/types.rs` (`validate_dependency_clauses`, retained-path validation), `headers/dependency_target.rs` (`classify_dependency_target`, `explicit_non_source_extension`)
- `src/build_system/create_project_modules/discovery_traversal.rs` (synthetic dependency resolution, `resolve_via_filesystem`, `resolve_module_root_bare_dependency`)
- `src/build_system/create_project_modules/discovery_provider_imports.rs` (`resolve_provider_prefix_to_canonical_path`)
- `src/build_system/create_project_modules/module_namespace/mod.rs` (`resolve_dependency`, `resolve_single_file_package_dependency`, `resolve_provider_target`, `reject_invalid_path_components`, `reject_hidden_directory_components`, `path_contains_dotdot`, `extensionless_portable_path`)
- `src/build_system/create_project_modules/file_reference_resolution.rs` (helpers, `invalid_components_failure`, `authored_directory_exclusion`, case checks)
- `src/build_system/path_validation.rs`, `src/compiler_frontend/utilities/portable_path_display.rs`
- `src/build_system/output/output_path.rs` and `output/policy.rs` (underscore rule sites)
- `src/build_system/create_project_modules/source_tree_index.rs` (hidden-directory and source-kind helpers)
- `src/compiler_frontend/module_compilation/service.rs` (resolved file-reference validation call sites)
- `src/compiler_frontend/source_packages/root_file.rs` (`dependency_path_references_config_file`)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening text, `Architectural invariants`, `Prepared-source orchestration > Physical reference resolution` and `Content-discovery worklist`, `Project and package topology > Module roots and entry roles` and `Module-root-relative dependency clauses`, `Resource linking and output placement`
- `docs/compiler-data-layout-design.md`: `Authority and ownership`, `Genuine path interning`, `Compact source-owned tokens > Path syntax table`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no `frontend.paths` row. `frontend.symbols` (AUD-0006) covers path interning, not resolution.
- `docs/roadmap/completed_audits_log.md` and closed AUD-0006: no overlap with resolution or file-reference code.
- `docs/roadmap/open-audit-findings.md`: AUD-0039-F02 (dev-server watcher reimplements the hidden-directory rule) overlaps F03 and is linked rather than duplicated.
- `docs/bug-reports.md`: no entry for this area.
- `docs/roadmap/plans/`: no active plan touches `compiler_frontend/paths`, `ProjectPathResolver` or dependency path validation.

## Findings

### AUD-0051-F01: File-relative dependency resolution survives although every dependency path rejects `.` and `..` before Stage 0

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - both RetainedDependencyPath constructors (file_dependency_clauses.rs:223, qualified_references.rs:361) run validate_dependency_path, which rejects any `..` and a leading `.`, and every production caller of resolve_dependency_to_source_file (discovery_traversal.rs:758, 775, 889) and of join_and_normalize_components (path_resolution.rs:360, discovery_provider_imports.rs:263) receives a retained path or a prefix of one, so the RelativeToFile mode is unreachable outside unit tests.

#### Evidence

The header stage owns dependency-path spelling validation and rejects every relative marker:

- `src/compiler_frontend/headers/dependency_paths.rs:48-57` rejects any `..` component and `:60-70` rejects a leading `.`.
- Every retained dependency path is validated before it exists. The only two `RetainedDependencyPath` constructors are `headers/file_dependency_clauses.rs:223` (after `validate_dependency_path` at `:98`) and `headers/qualified_references.rs:361` (after `validate_dependency_path` at `:355`). `headers/types.rs:2272` and `:2367` re-check retained clauses as internal invariants.
- The tokenizer only allows `.`/`..` as a leading run (`const_paths/components.rs:160-213`), so no other relative position exists.

The resolver still carries a complete file-relative resolution mode for exactly those spellings:

- `compile_time_paths.rs:10-11` `CompileTimePathBase::RelativeToFile` ("Resolved relative to the declaring file (`./` or `../`)").
- `path_normalization.rs:74-87` `is_relative_dependency_path` returns true only for a first component of `.` or `..`.
- `path_resolution.rs:441-447` selects the declaring file's directory as the base when that predicate holds.
- `dependency_resolution.rs:150-155` gives `RelativeToFile` its own case-comparison arm that skips leading `.` components.
- `path_normalization.rs:109-112` `join_and_normalize_components` interprets `.` and `..`, which no dependency input can contain.
- `src/build_system/create_project_modules/discovery_traversal.rs:756-764` branches on `is_relative_dependency_path` before module-root resolution. Its input is `provider.path` from a `RetainedDependencyPath`, so the true branch is unreachable.

Production callers of `resolve_dependency_to_source_file` are `discovery_traversal.rs:758`, `:775` (retained paths) and `:889` (a module prefix joined to a retained path). None can start with `.` or `..`. The only exercise of the mode is a direct unit test, `paths/tests/path_resolution_tests.rs:508` (`[".", "helper"]`), which builds a path the header would reject. The `..` tests at `:945` and `:1033` likewise drive the resolver with unvalidated paths.

#### Counter-explanation tested

- *Defence in depth at a trust boundary.* The resolver's inputs are compiler-owned retained facts, not external input. If a relative path ever reached it, that would be a broken header invariant. Resolving it against the declaring file would hide the bug. It would also contradict `build-system-design.md` (`Module-root-relative dependency clauses`: "Parent components and `@./...` are invalid").
- *Another producer, such as config, provider manifests or generated paths, might build dependency `PathId`s.* No such path exists. Every caller of `resolve_dependency_to_source_file`, `resolve_dependency_as_compile_time_path` and `is_relative_dependency_path` traces to a header-validated `RetainedDependencyPath`. `discovery_provider_imports.rs:234-288` builds its own base and never selects `RelativeToFile`.
- *An active migration might need it.* No plan names it.

Disproof would be a production producer of a dependency `PathId` that bypasses `headers/dependency_paths.rs::validate_dependency_path`.

#### Violated contract or cost

`AGENTS.md`: "Keep one current implementation path" and "Remove ... dead code". The build-system contract makes file-relative dependencies invalid, yet the resolver keeps a fourth base kind, a predicate, a case-comparison arm, normalization arms and a caller branch for them. A reader of `resolve_path_base` or `discovery_traversal.rs:756` reasonably concludes `./x` is supported. The `RelativeToFile` case arm must also be kept consistent with the other two for no runtime benefit.

#### Root owner

`src/compiler_frontend/paths/` (`compile_time_paths.rs`, `path_normalization.rs`, `path_resolution.rs`, `dependency_resolution.rs`), with the dead caller branch in `src/build_system/create_project_modules/discovery_traversal.rs`.

#### Suggested correction

Non-authorising. Delete `CompileTimePathBase::RelativeToFile`, `is_relative_dependency_path`, the relative arm of `resolve_path_base` (then the declaring-file parent lookup it needs), the `RelativeToFile` arm in `validate_dependency_case_sensitivity` and the true branch at `discovery_traversal.rs:756`. Reduce `join_and_normalize_components` to a plain join, or replace it with `Path::join` over components. Move the hidden-base exemption test (`path_resolution_tests.rs:498-523`) to a module-root or package-root base, and drop resolver tests that assert behaviour for header-rejected spellings.

#### Fix scope and preserved invariants

Preserve every user diagnostic for `.`/`..` (header owner), entry-root and source-package base selection, the hidden-base exemption, and case-mismatch evidence for both remaining bases. No change to the `MOTH-IMPORT-*` codes.

#### Required validation

Targeted `cargo test` for `compiler_frontend::paths` and the build-system discovery tests, plus the `tests/cases/` import-path cases that exercise `.`/`..` rejection.

#### Linked findings

AUD-0051-F02 (repeated downstream `..` rejection). AUD-0052-F01 (base-kind vocabulary).

### AUD-0051-F02: The `..` dependency rule is re-checked after header validation, including a byte-identical helper copy

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the four re-checks (path_resolution.rs:340-347, reject_invalid_path_components at module_namespace/mod.rs:934 and 1185, and path_contains_dotdot at 1098, a line-for-line copy of dependency_contains_dotdot) all receive header-validated paths; the suggested correction wrongly kept a 'bare-file' check in reject_invalid_path_components, which is itself the header-owned leading `.`/`..` rule, so the correction now deletes the whole function.

#### Evidence

The owning check is `headers/dependency_paths.rs:48-57` (any `..`) and `:60-70` (leading `.`). It runs for every clause and qualified occurrence (see F01). After it runs, the same rule is checked again by:

- `src/compiler_frontend/paths/path_resolution.rs:340-347`, which calls `path_normalization.rs:62-72` `dependency_contains_dotdot` and emits the same `InvalidImportPathReason::ParentDirectorySegment`.
- `src/build_system/create_project_modules/module_namespace/mod.rs:1797-1824` `reject_invalid_path_components` (any `..`, then leading `.` or `..`). It is called from `resolve_dependency` (`:934`) and `resolve_single_file_package_dependency` (`:1185`), whose input is a `&RetainedDependencyPath`.
- `module_namespace/mod.rs:1098-1104` in `resolve_provider_target`, through `module_namespace/mod.rs:1889-1899` `path_contains_dotdot`. That function is a line-for-line copy of `path_normalization.rs:62-72` `dependency_contains_dotdot` under another name.

#### Counter-explanation tested

- *Each re-check guards a different input.* All four sites receive retained dependency paths or a module prefix joined to one. None accepts unvalidated spelling. Their diagnostics also carry the same reason code the header already emitted, so they cannot add user information.
- *Directory and single-file discovery are independent pipelines that each need the rule.* Both pipelines consume the same header-prepared clauses. The rule belongs to clause preparation, which both share.
- *The duplicate helper is cheaper than an import.* `path_contains_dotdot` sits beside an import of `crate::compiler_frontend::paths::path_resolution::explicit_dependency_source_kind` (`module_namespace/mod.rs:55`), so the module already depends on the paths owner.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule" and "Don't re-implement what's a few files over". There are four implementations of one spelling rule. A change to it, such as allowing a new relative form or changing the reason, needs coordinated edits in the header, the frontend resolver and two build-system functions. A missed site becomes a silent divergence between directory and single-file builds.

#### Root owner

`src/compiler_frontend/headers/dependency_paths.rs` owns the rule. The redundant consumers are in `src/compiler_frontend/paths/` and `src/build_system/create_project_modules/module_namespace/`.

#### Suggested correction

Non-authorising. Delete `dependency_contains_dotdot` and its call in `resolve_dependency_as_compile_time_path`. Delete `path_contains_dotdot` and `reject_invalid_path_components` (verifier correction: that function holds only the `..` check and a leading-`.`/`..` bare-file branch, both already rejected by the header, so nothing in it lacks a header owner; hidden-directory rejection lives separately in `reject_hidden_directory_components` and stays). If an internal invariant assertion is wanted at Stage 0, use one `compiler_bug!`-lane check, not a second user diagnostic.

#### Fix scope and preserved invariants

Preserve the user-facing `.`/`..` diagnostics and their spans, which the header emits with `Some(path_span)` while the downstream copies often emit `None`. Preserve hidden-directory and explicit-extension rejection in `module_namespace`.

#### Required validation

`tests/cases/` import-path rejection cases in both directory and single-file modes, plus targeted `module_namespace` and `paths` unit tests.

#### Linked findings

AUD-0051-F01.

### AUD-0051-F03: The hidden source-directory rule has a named owner but is inlined at four build sites

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - file_reference_resolution.rs:897-907, module_namespace/mod.rs:1833-1852, output_path.rs:140-146 and output/policy.rs:327-335 each restate starts_with('_') instead of calling the pub(crate) directory_name_is_hidden owner that source_tree_index.rs:174 uses, and the output sites document that they exist to stay hidden from discovery.

#### Evidence

`src/compiler_frontend/paths/path_normalization.rs:13-19` defines `directory_name_is_hidden` ("Whether a directory name is hidden from source discovery by the `_` prefix"), and `:21-37` applies it below a selected root. Source discovery uses it (`source_tree_index.rs:174`). These sites restate the predicate as `starts_with('_')` instead:

- `src/build_system/create_project_modules/file_reference_resolution.rs:897-907` `authored_directory_exclusion`: authored file-value directory components.
- `src/build_system/create_project_modules/module_namespace/mod.rs:1833-1852` `reject_hidden_directory_components`: authored dependency directory components, with the same "only non-final components are proven directories" rule.
- `src/build_system/output/output_path.rs:140-146` `normalize_directory_output_relative_path`: an output folder must contain an `_` component "so generated content is mechanically excluded from the source tree" (`:129`).
- `src/build_system/output/policy.rs:327-335` `output_path_components_are_hidden`: the same output-exclusion property.

The dev-server watcher copy (`src/projects/dev_server/watch.rs:197-210`) is already filed as AUD-0039-F02 and is not repeated here.

#### Counter-explanation tested

- *Output-folder `_` handling is a separate output naming policy.* The output code states its purpose as keeping generated output out of source discovery. Its correctness therefore depends on matching the discovery predicate. If discovery's hidden rule changed, output folders would silently become discoverable source.
- *A one-character prefix test is too small to share.* The cost is not the expression. It is four restatements of a policy that must agree with the discovery owner, with no reference back to it. The owner already exists and is `pub(crate)`. No new abstraction is needed.
- *The authored-path checks operate on strings, not filesystem names.* `directory_name_is_hidden` takes `&str`, so it fits both string-based sites directly.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule" and "Reuse existing utilities". Discovery exclusion, dependency rejection, file-value rejection and output placement must all agree on what "hidden" means. Today agreement relies on four call sites happening to use the same literal.

#### Root owner

`src/compiler_frontend/paths/path_normalization.rs::directory_name_is_hidden`. Consumers are in `src/build_system/create_project_modules/` and `src/build_system/output/`.

#### Suggested correction

Non-authorising. Replace each inline `starts_with('_')` with `directory_name_is_hidden`, keeping each site's component-selection logic (final component exempt and so on). Consider whether `output/policy.rs` can call `path_has_hidden_component_below` directly.

#### Fix scope and preserved invariants

Preserve each site's existing component window, root exemption and diagnostic reason (`HiddenDirectory`, `HiddenPath`, `VisibleDirectoryOutputPath`). No behaviour change intended.

#### Required validation

Targeted output-path, file-reference and namespace unit tests, plus the hidden-directory `tests/cases/`.

#### Linked findings

AUD-0039-F02 (dev-server watcher copy of the same rule).

### AUD-0051-F04: `resolve_dependency_as_compile_time_path` exposes a base kind that only tests read

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - resolve_dependency_as_compile_time_path's only production caller (path_resolution.rs:278) discards the base kind, and the 13 other references are all in path_resolution tests.

#### Evidence

`src/compiler_frontend/paths/path_resolution.rs:314-420` is `pub(crate)` and returns `Result<(CompileTimePathBase, PathBuf), _>`. Its only production caller is the sibling wrapper `path_resolution.rs:278`, which discards the base (`let (_, canonical) = ...`). Every reader of the tuple's first element is a test: `paths/tests/path_resolution_tests.rs:207`, `:269`, `:351`, `:759`, `:812`, `:855`, `:911`. Whole-repository search finds no other caller.

The wrapper adds two things on top. It builds a `DiagnosticStringBuilder` from a `&mut StringTable`. It also re-derives the source kind from the canonical extension (`:287-303`, `source_kind_for_canonical_path` at `:460-463`).

#### Counter-explanation tested

- *The base kind is a useful test seam for package-prefix selection.* Package-prefix selection is already exposed through `source_package_root_for_dependency` (`:150-163`), which returns `DependencyPathBase` with the kind. Build-system code already calls it (`discovery_provider_imports.rs:245`), so tests can assert the base there without widening the resolution entry point.
- *Two entry points serve two string-table shapes.* Only one shape has a production caller.

#### Violated contract or cost

The style guide warns against "tuple-heavy returns where a named struct would explain the result", and `AGENTS.md` asks for one current API path. Here a second `pub(crate)` resolution entry point and a tuple element exist so tests can observe an intermediate. Readers must work out which of two near-identical methods production uses, and the tests pin an internal shape rather than resolver behaviour.

#### Root owner

`src/compiler_frontend/paths/path_resolution.rs`.

#### Suggested correction

Non-authorising. Collapse to one `resolve_dependency_to_source_file` that returns `ResolvedDependencyFile`. Make the inner step private, or fold it in, returning only the canonical path and candidate. Retarget base-kind tests to `source_package_root_for_dependency` or to resolved-path assertions.

#### Fix scope and preserved invariants

Preserve every diagnostic, the order of checks (config spelling, explicit extension, ambiguity, missing target, unsupported kind, boundary, case) and the canonical-extension source-kind rule.

#### Required validation

`compiler_frontend::paths` unit tests and the discovery tests that resolve dependencies through the resolver.

#### Linked findings

AUD-0052-F01 (the method name), AUD-0052-F03 (validation helpers it calls).

### AUD-0051-F05: The explicit-extension rule for path components is implemented twice inside the area

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - has_explicit_extension (resource_identity.rs:83-96) applies the same Some(0)|None / dot+1<len rule as explicit_extension (file_references.rs:125-132) to the final component, and resource identity relies on the two agreeing for the diagnostic-versus-infrastructure split.

#### Evidence

- `src/compiler_frontend/paths/file_references.rs:125-132` `explicit_extension(name)` returns `None` for no dot or a leading dot, `Some` when text follows the last dot, else `None`. It drives file-reference classification (`:117-122`) and export-route validation (`headers/dependency_paths.rs:110`).
- `src/compiler_frontend/paths/resource_identity.rs:83-96` `has_explicit_extension(spelling)` takes the final `/` component and applies the same three-way rule: `Some(0) | None => false`, otherwise `dot + 1 < len`. For any final component it equals `explicit_extension(component).is_some()`.

The two copies are coupled by contract. `resource_identity.rs:28-30` and `:57-61` state that a missing extension is an internal invariant because "prepared file-reference classification reports those authoring mistakes ... before identity is built". That guarantee only holds while both copies agree.

#### Counter-explanation tested

- *Identity validation should be independent of classification to catch common-mode defects.* The identity check is not an oracle. It restates the invariant that classification must establish, and a common-mode error would pass both copies anyway. A drift in either copy would turn an authoring mistake into an `InfrastructureFailure`, violating the failure-lane contract, rather than catching a bug.
- *They operate on different inputs (component vs portable spelling).* `has_explicit_extension` first reduces to the final component, after which the inputs are the same.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule". Two definitions of "has an explicit extension" in one module tree must stay identical for the diagnostic and infrastructure lanes to split correctly.

#### Root owner

`src/compiler_frontend/paths/file_references.rs::explicit_extension`.

#### Suggested correction

Non-authorising. Implement `has_explicit_extension` by applying `explicit_extension` to the final component, or call it inline, and delete the private copy.

#### Fix scope and preserved invariants

Preserve dotfile and trailing-dot behaviour and the `InfrastructureFailure` lane for identity construction.

#### Required validation

`resource_identity_tests.rs` and `file_reference_tests.rs`.

#### Linked findings

None.

#### Resolution 2026-12-03

Resource paths, file values and authored dependency components share the exact final-dot rule. Portable component extraction and native spelling retain their existing owners. Twenty resource-path and file-reference tests, the provider-extension test and three exact CLI cases passed.

### AUD-0051-F06: `ResolvedFileReferenceTable::validate` re-proves map invariants that only `push` can establish

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - push is the only writer of the private targets/by_key fields (no test pokes them), and validate re-proves their pairing with three compiler_bug! passes on every module compile (service.rs:141, 268), leaving class_accepts_outcome as the only check of external input.

#### Evidence

`src/compiler_frontend/paths/file_references.rs:222-226` keeps `targets` and `by_key` private. The only writer is `push` (`:277-296`), which inserts into both together and rejects duplicate keys. `validate` (`:311-354`) then runs three structural passes, each ending in `compiler_bug!`: a length comparison (`:312-317`), a per-row re-lookup with pointer equality (`:318-330`), and a per-key bounds and agreement walk (`:339-352`). Each message says the state is impossible because "only push inserts both maps". The one meaningful check is `class_accepts_outcome` (`:331-336`), which validates values supplied by build-system callers. `validate` runs once per module compilation (`module_compilation/service.rs:141`, `:268`).

#### Counter-explanation tested

- *Defensive checks protect against future writers.* Rust privacy already restricts writers to this file, and the messages themselves declare the states impossible. A future writer added in this file would be reviewed against `push`. The checks add a full hash-indexed walk of the table on every module compile (unmeasured, no speedup claimed) and about 30 lines that readers must verify.
- *`compiler_bug!` documents the invariant.* The doc comment on the struct or `push` can document it without re-executing it.

#### Violated contract or cost

The redundancy checklist asks whether a defensive case exists only to re-verify an invariant already enforced by construction. These do, and they obscure the one check that validates external input.

#### Root owner

`src/compiler_frontend/paths/file_references.rs`.

#### Suggested correction

Non-authorising. Reduce `validate` to the `class_accepts_outcome` walk, and document the paired-map invariant on `push`.

#### Fix scope and preserved invariants

Preserve duplicate-key rejection in `push`, class/outcome validation and its `InfrastructureFailure` lane.

#### Required validation

`file_reference_tests.rs` (including the class-mismatch test at `:225`) and module compilation tests.

#### Linked findings

None.

## Checked and clean

- **Reserved config spelling checks in resolution.** `path_resolution.rs:323-327` (authored final component), `path_normalization.rs:174-187` and `:200-206` (candidate-derived spelling and parent fallback), and `dependency_resolution.rs:82-89` (canonical target reached through an alias) each catch a different spelling route. Not redundant.
- **Explicit source-extension rejection.** `module_namespace` reuses `path_resolution::explicit_dependency_source_kind` instead of copying it. The header only rejects `.moth`, while `.mtf`/`.md` rejection happens at Stage 0 as the design requires.
- **Path to `SourceFileKind` by extension.** `path_resolution.rs:460-463`, `file_reference_resolution.rs:47-52`, `source_tree_index.rs:1958-1963` and `moth_template/input.rs:731-736` repeat a three-line `extension()` then `SourceFileKind::from_extension` chain. All delegate to the single owner `SourceFileKind::from_extension`. A shared `from_path` would be cosmetic, so they are kept local.
- **`module_roots.rs`.** `ModuleRootTable` is the sole consumer-facing index of Stage 0 root records. Its `ProjectPathResolver` forwarders (`path_resolution.rs:179-215`) each have several production callers across headers and build code. They are accepted as the resolver's public surface, not thin redundant wrappers.
- **`module_resources.rs`.** The `source_association_keys` set beside the `source_associations` vector is an insertion-ordered dedup that preserves deterministic association order. It is not parallel state.
- **`resource_identity.rs`.** `PortableResourcePath` reuses `semantic_identity::portable_relative_logical_path_from` rather than rebuilding component validation. Owner types carry no duplicated package identity.
- **`portable_path_display` and `build_system/path_validation.rs`.** The paths module uses `portable_path_text` only for `InfrastructureFailure` text, as `AGENTS.md` requires, and never for keys. `check_if_valid_path` validates CLI input paths and does not overlap dependency resolution.
- **Case validation.** `dependency_resolution.rs:111-184` (canonical comparison) and `file_reference_resolution.rs:770-836` (lexical directory walk before symlink resolution) differ in algorithm and timing by design. They are not equivalent behaviour. See the incidental lead in the coordinator report about symlinked dependencies.
- **`path_syntax.rs` table API.** One table per source, remap and rebind in one place each, with no parallel store.

## Limitations

- `const_paths/**` is path-literal tokenization and is excluded by the sweep brief (syntax migration). It was read only to establish which spellings reach the resolver.
- `path_syntax.rs` construction (`try_push_*`) is driven by the tokenizer and may be reshaped by the syntax migration. Only its stable table API was audited.
- No builds or tests were run. Reachability conclusions depend on the traced producers listed in each finding.
- Neighbouring build-system files were read only where they consume or duplicate `paths` rules. They are not covered for this kind.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited path and line range for F01-F06, traced the `RetainedDependencyPath` constructors and their `validate_dependency_path` calls, every production caller of `resolve_dependency_to_source_file`, `resolve_dependency_as_compile_time_path`, `is_relative_dependency_path`, `join_and_normalize_components` and `resolve_provider_target`, searched for `directory_name_is_hidden` and inline `starts_with('_')` rules, and checked writers of `ResolvedFileReferenceTable` (including its test module).
- Result: 5 confirmed (F01, F03, F04, F05, F06), 1 confirmed with correction (F02, suggested correction), 0 rejected.
- Limitation: static verification only. No builds or tests were run. Reachability rests on text search plus the traced producers.
