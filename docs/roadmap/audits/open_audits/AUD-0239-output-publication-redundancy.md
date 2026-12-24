# AUD-0239: Output publication redundancy (manifest, writer and orchestrator)

- State: `complete`
- Kind: `Redundancy`
- Area: `build.output_publication` - `manifest.rs`, `writer.rs` and `orchestrator.rs` under `src/build_system/output/` (direct path/ownership helpers read as evidence only).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Revision `f4dfa13e9c55268c63eb095f2fdfd073e17d3092` (exact tree `0d779963303be79247521b49ef1966e2289ae011`, clean local `main`). Static source trace with independent read-only reviewer challenge; no production or test files modified.

## What was inspected

Audited in scope (`src/build_system/output/`):

- `orchestrator.rs` (lines 1-128: `WriteMode`, `WriteOptions`, `write_project_outputs`, `write_project_outputs_inner`).
- `writer.rs` (lines 1-757: `OutputRejectionReason`, `PreparedOutputWrite`, `PreparedDestination`, `prepare_output_write`, `prepare_one_destination`, `prepare_manifest_destination`, `reject_canonical_destination_conflicts`, `validate_existing_destination`, `inspect_hard_link_count`, `OutputWriteSummary`, `emit_prepared_output_files`, `create_parent_dir_if_needed`, `write_string_output`, `write_bytes_output`).
- `manifest.rs` (lines 1-1422: `build_profile_manifest_name`, `build_profile_from_manifest_name`, `PreparedOutputCleanup`, `OutputCleanupFinalization`, `ManifestReadResult`, `BuildManifest`, `ManifestRecoveryReason`, `ManifestCleanupReport`, `prepare_output_cleanup`, `finalize_output_cleanup`, `validate_relative_output_path`, `reject_dangerous_output_root`, `validate_directory_output_root_safety`, `validate_single_file_output_root_safety`, `read_build_manifest`, `write_build_manifest`, `inspect_stale_artifact`, `remove_manifest_tracked_stale_artifacts`, `parse_manifest_paths`, `read_v4_build_manifest`, `read_v3_build_manifest`, `invalid_manifest_metadata`, `invalid_manifest_metadata_with_owner`, `manifest_owner_metadata_result`, `parse_manifest_managed_extensions`, `describe_extension_set`, `manifest_owner_conflict_failure`, `recoverable_manifest_warning`, `remove_empty_parent_dirs`, `is_dangerous_system_path` and platform helpers, `remove_empty_dir_if_safe`).

Read as boundary/caller evidence only (not audited coverage):

- `src/build_system/output/mod.rs`
- `src/build_system/output/output_path.rs`
- `src/build_system/output/output_roots.rs`
- `src/build_system/output/policy.rs`
- `src/build_system/build_profile.rs`
- `src/build_system/utils.rs`
- Selected sections of `src/build_system/output/tests/manifest_tests.rs` (lines 95-190) and `src/build_system/tests/build_cleanup_tests.rs` (lines 60-85, 1000-1060, 1665-1695), plus caller searches across `src/` and `crates/`.

## Authorities read

- `AGENTS.md`
- [Audit guide](../../audit-guide.md), [Redundancy checklist](../../audit-kinds/redundancy.md), and [report schema](../README.md)
- [Build system design](../../../build-system-design.md) (`Output ownership`)
- [Compiler design overview](../../../compiler-design-overview.md) (opening authority text and `Architectural invariants`)
- [Validation gates](../../../developer-docs/style-guide/validation.mtf)

## Existing findings and active plans checked

- [Audit log](../../audit-log.md): `build.output_publication` had only `Correctness 2026-11 @d6b323082 partial stale` and no Redundancy coverage.
- [AUD-0042-F06](./AUD-0042-build-project-config-style.md#aud-0042-f06-top-level-build_system-layout-an-output-owned-utilsrs-and-a-modrs-without-a-map): already tracks top-level `src/build_system/utils.rs` placement/dependency direction under `build.project_config`; not duplicated here.
- [Open audit findings](../../open-audit-findings.md), [bug reports](../../../bug-reports.md), and [roadmap](../../roadmap.md): no overlapping redundancy findings or active plans for `manifest.rs`, `writer.rs`, or `orchestrator.rs`.

## Findings

### AUD-0239-F01: Writer destination preparation discards `PortableRelativePath`, leaves `NonPortablePathComponents` unreachable, and re-parses validated paths

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

- `writer.rs:229` is the sole repository caller of `manifest::validate_relative_output_path` (`manifest.rs:335-375`). `manifest.rs` never calls it, yet it reaches back into `super::writer::OutputRejectionReason::InvalidRelativeOutputPath` (`manifest.rs:345, 372`).
- `validate_relative_output_path` calls `output_path::normalize_relative_path` (`output_path.rs:304-308`), which calls `parse_native_relative_path`, discards the validated `PortableRelativePath`, and returns `PathBuf`.
- `writer.rs:230-236` immediately re-parses `&relative_path` via `output_path_identity(&relative_path)` and maps `Err` to `OutputRejectionReason::NonPortablePathComponents` (`writer.rs:37, 72, 234`). Every component in `relative_path` is already validated non-empty UTF-8 with no `/`, `\`, `:`, control characters, `.`, `..`, or reserved Windows device names, so `to_path_buf()` cannot produce an invalid path. `NonPortablePathComponents` has zero references anywhere else in `src/` or tests.
- `writer.rs:237` re-parses `&relative_path` a third time via `path_starts_with_component_identity(&relative_path, Path::new(BUILD_MANIFEST_FILENAME))`, which also re-parses the constant `BUILD_MANIFEST_FILENAME`.
- `writer.rs:303` calls `is_lossless_portable_relative_path(&canonical_relative_path)` (which adds nothing beyond `parse_native_relative_path` because `has_invalid_portable_component_spelling` already rejects control characters including `\r`/`\n` and `parse_native_relative_path` rejects empty segments, `.`, `..`, and literal `\`), discarding the parsed result. `writer.rs:317` re-parses `canonical_relative_path` via `path_starts_with_component_identity`.
- `reject_canonical_destination_conflicts` (`writer.rs:402-403, 420-421`) calls `output_path_component_identities(&destination.canonical_relative_path).expect("preflight already validated canonical relative output path")` twice per destination — loop 2 re-parses the same `Vec<String>` keys that loop 1 already inserted into `destinations_by_identity`. Moreover, `PreparedDestination::canonical_relative_path` (`writer.rs:126, 345`) is read only inside `reject_canonical_destination_conflicts`.

#### Counter-explanation tested

Keeping `validate_relative_output_path` in `manifest.rs` gives a single error-mapping helper for relative paths, and `PreparedDestination::canonical_relative_path` keeps the path type uniform. This fails because `writer.rs:229` is the only caller of `validate_relative_output_path`, its `\r`/`\n` pre-check only customizes the error prose under the same `InvalidRelativeOutputPath` reason (no test asserts that prose; `invalid-relative-output-path` is asserted in `build_orchestration_tests.rs`), and `output_path.rs` explicitly documents `PortableRelativePath` as the single parsed representation meant to prevent repeated lexical parsing. Disproved if any caller outside `writer.rs` needed `validate_relative_output_path`, if `NonPortablePathComponents` could fire after `parse_native_relative_path` succeeded, or if `emit_prepared_output_files` read `canonical_relative_path` (it uses only `kind`, `relative_path`, and `destination`).

#### Violated contract or cost

Single-owner validated representation (`output_path.rs` contract and `redundancy.md` sections 2-3): unreachable rejection variant, inverted `manifest.rs -> writer.rs` helper ownership, two `.expect(...)` reparses, and 3-4 redundant lexical parses per destination. No performance speedup is claimed.

#### Root owner

`src/build_system/output/writer.rs` (with `validate_relative_output_path` moved from `src/build_system/output/manifest.rs` or folded into `prepare_one_destination` returning `PortableRelativePath`).

#### Suggested correction

Non-authorising. Parse authored and canonical relative paths once to `PortableRelativePath` in `writer.rs`, move `validate_relative_output_path` out of `manifest.rs` (keeping the line-break prose if desired), delete the unreachable `NonPortablePathComponents` variant, compare the first component identity against a constant without re-parsing `BUILD_MANIFEST_FILENAME`, and replace `PreparedDestination::canonical_relative_path` with `canonical_identity_components: Vec<String>` so `reject_canonical_destination_conflicts` preserves deterministic preparation order without `.expect(...)` reparses.

#### Fix scope and preserved invariants

`writer.rs`, `manifest.rs` (removing `validate_relative_output_path`), and optional follow-up if `is_lossless_portable_relative_path` becomes unused. Must preserve `InvalidRelativeOutputPath` and all other live `OutputRejectionReason` values, deterministic `FileAncestorConflict` ordering, and all authored/canonical reserved-manifest checks.

#### Required validation

`cargo test -p moth --lib build_system::output` and `cargo test -p moth --lib build_system::tests::build_orchestration_tests`.

#### Linked findings

None.

### AUD-0239-F02: `manifest.rs` repeats `output_root` canonicalization in `validate_directory_output_root_safety` and `remove_empty_parent_dirs`

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

- **Exact in-function duplicate:** `validate_directory_output_root_safety` (`manifest.rs:405-415`) calls `canonicalize_output_path(output_root)` at line 405, then calls `super::policy::validate_directory_output_root_containment(output_root, project_root)` at line 415, which immediately calls `canonical_output_root_for_identity(output_root)` -> `canonicalize_output_path(output_root)` (`policy.rs:307`) with zero intervening mutation.
- **Exact caller-to-callee duplicate:** `remove_manifest_tracked_stale_artifacts` (`manifest.rs:724`) computes `canonical_output_root` via `canonicalize_output_path(output_root)`, then passes raw `output_root` to private sole-caller `remove_empty_parent_dirs` (`manifest.rs:760-764`), which calls `canonicalize_output_path(output_root)` again (`manifest.rs:1066`) for every removed stale file.
- **Related cross-stage note (nuanced):** In `orchestrator.rs:65, 77`, `prepare_output_write` (`writer.rs:152`) already computes `prepared_write.canonical_output_root` before `prepare_output_cleanup` runs `validate_directory_output_root_safety` / `validate_single_file_output_root_safety` with no intervening filesystem mutation. Note that `prepare_output_write` fails with `DanglingSymlinkInOutputRoot` (`writer.rs:156`) before `prepare_output_cleanup` can fail with `OutputRootDanglingSymlink` (`manifest.rs:409, 452`), though `OutputRootDanglingSymlink` remains reachable via direct callers (`policy_tests.rs:60, 64, 373, 807`, `build_cleanup_tests.rs:442`, `manifest_tests.rs:47`).

#### Counter-explanation tested

Re-canonicalizing before destructive cleanup protects against concurrent symlink changes between preflight and deletion. That counter-explanation applies to `finalize_output_cleanup` -> `remove_manifest_tracked_stale_artifacts` (`orchestrator.rs:125`), which runs **after** `fs::create_dir_all(output_root)` (`orchestrator.rs:92`) and `emit_prepared_output_files` (`orchestrator.rs:108`) — so that post-emission canonicalization is **not** filed as redundant here. It does **not** justify canonicalizing `output_root` twice consecutively inside `validate_directory_output_root_safety` (`manifest.rs:405` -> `policy.rs:307`), nor discarding `canonical_output_root` right before calling `remove_empty_parent_dirs` (`manifest.rs:724` -> `1066`). Removing `manifest.rs:405` instead of passing the canonical root would break the `OutputRootDanglingSymlink` distinction (since `policy.rs:307` maps `DanglingSymlink` to `ResolvesOutsideProjectRoot`), so the existing `manifest.rs:405` error mapping must stay.

#### Violated contract or cost

Redundant filesystem canonicalization of the same `output_root` within one synchronous call boundary (`redundancy.md` section 3), plus inconsistent snapshot reuse inside `remove_empty_parent_dirs`. No performance speedup is claimed.

#### Root owner

`src/build_system/output/manifest.rs` (with a canonical-root helper in `src/build_system/output/policy.rs`, preserving `validate_directory_output_root_containment` for direct callers).

#### Suggested correction

Non-authorising. Pass `&canonical_output_root` from `remove_manifest_tracked_stale_artifacts` into `remove_empty_parent_dirs` (deleting `manifest.rs:1066`). In `policy.rs`, factor the post-canonicalization body of `validate_directory_output_root_containment` into a helper accepting an already-canonicalized root (preserving `normalize_windows_verbatim_path` on Windows) so `validate_directory_output_root_safety` calls it without re-canonicalizing `output_root`. Keep the post-emission canonicalization in `remove_manifest_tracked_stale_artifacts` and keep `validate_*_output_root_safety` standalone for direct callers.

#### Fix scope and preserved invariants

`manifest.rs` and `policy.rs`. Must preserve `OutputRootDanglingSymlink` vs `OutputRootNotInsideProject`, Windows verbatim normalization, direct test callers (`policy_tests.rs`, `build_cleanup_tests.rs`, `manifest_tests.rs`), and post-emission safety before `fs::remove_file`.

#### Required validation

`cargo test -p moth --lib build_system::output` and `cargo test -p moth --lib build_system::tests::build_cleanup_tests`.

#### Linked findings

None.

### AUD-0239-F03: `manifest.rs` re-parses each manifest path multiple times sequentially in `inspect_stale_artifact` and `parse_manifest_paths`

- State: `candidate`
- Kind: `Redundancy`

#### Evidence

- In `inspect_stale_artifact` (`manifest.rs:667-673`):
  - line 667 calls `!is_lossless_portable_relative_path(stale_path)` (which invokes `normalize_relative_path` -> `parse_native_relative_path` and discards the result),
  - line 670 immediately calls `normalize_relative_path(stale_path)` again,
  - line 673 calls `path_starts_with_component_identity(&relative_path, Path::new(BUILD_MANIFEST_FILENAME))` (third parse of the path plus constant `BUILD_MANIFEST_FILENAME`).
  - When called from `reject_retained_path_conflicts` (`manifest.rs:105`), the caller also already called `output_path_identity(stale_path)`.
- In `parse_manifest_paths` (`manifest.rs:785-797`):
  - line 785 checks `line.contains(['\r', '\n'])` (already rejected by `character.is_control()` in `output_path.rs:188-190`),
  - line 788 calls `is_lossless_portable_relative_path(&path)` (parse 1),
  - line 791 calls `output_path_identity(&path)` (parse 2),
  - line 794 calls `normalize_relative_path(&path)` (parse 3),
  - line 795 calls `path_starts_with_component_identity(&normalized_path, Path::new(BUILD_MANIFEST_FILENAME))` (parse 4 plus constant `BUILD_MANIFEST_FILENAME`).

#### Counter-explanation tested

`inspect_stale_artifact` must revalidate entries itself because `remove_manifest_tracked_stale_artifacts` has direct test callers (`build_cleanup_tests.rs:365, 788, 1313, 1359`) and manifest files on disk are untrusted input. That justifies validating once inside `inspect_stale_artifact` and once inside `parse_manifest_paths`, not discarding and re-parsing the same path 3-4 times on adjacent lines. Disproved if any of the repeated calls enforced a distinct rule (they all delegate to `parse_native_relative_path`).

#### Violated contract or cost

Repeated lexical parsing of one path inside the same function instead of consuming `PortableRelativePath` once (`output_path.rs` contract and `redundancy.md` section 3). No performance speedup is claimed.

#### Root owner

`src/build_system/output/manifest.rs` (consuming `output_path::parse_native_relative_path` / `PortableRelativePath`).

#### Suggested correction

Non-authorising. Call `parse_native_relative_path` once in `inspect_stale_artifact` and once in `parse_manifest_paths`, deriving `normalized_path` (`to_path_buf()`), `identity()`, and the reserved-manifest leading-component check directly from that `PortableRelativePath`.

#### Fix scope and preserved invariants

`manifest.rs` (`inspect_stale_artifact`, `parse_manifest_paths`). Must preserve untrusted-manifest validation, duplicate-identity rejection in `parse_manifest_paths`, direct callers of `remove_manifest_tracked_stale_artifacts`, and reserved `.moth_manifest` exclusion.

#### Required validation

`cargo test -p moth --lib build_system::output::tests::manifest_tests` and `cargo test -p moth --lib build_system::tests::build_cleanup_tests`.

#### Linked findings

AUD-0239-F01 (same root pattern of discarding `PortableRelativePath`, separate file/fix boundary).

### AUD-0239-F04: `describe_extension_set` in `manifest.rs` duplicates `CleanupPolicy::manifest_extensions_csv` in `policy.rs`

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `manifest.rs:1011-1017` defines private `describe_extension_set(extensions: &BTreeSet<String>) -> String`: if empty, returns `String::from(super::policy::NO_MANAGED_EXTENSIONS)`, else `join_extensions_csv(extensions)`. Sole callers are `manifest.rs:192-193` (`ManifestRecoveryReason::describe`).
- `policy.rs:134-139` defines `CleanupPolicy::manifest_extensions_csv(&self) -> String`: if empty, returns `NO_MANAGED_EXTENSIONS.to_owned()`, else `join_extensions_csv(&self.managed_extensions)`. Sole production caller is `manifest.rs:619` (`write_build_manifest`; tested at `manifest_tests.rs:171`).
- `policy::join_extensions_csv` (`policy.rs:366`) has only these two callers across the repository.

#### Counter-explanation tested

Diagnostic prose and manifest serialization could theoretically diverge later. In practice, `ManifestRecoveryReason::ManagedExtensionsMismatch` exists specifically to report the mismatch between the manifest's `managed_extensions` header and the active policy's encoding, so both must use the exact same `NO_MANAGED_EXTENSIONS` (`"(none)"`) and comma-joining format. Disproved if mismatch descriptions were intended to render a different format (they do not).

#### Violated contract or cost

Duplicated formatting rule in two files (`redundancy.md` section 3). Low impact.

#### Root owner

`src/build_system/output/policy.rs`.

#### Suggested correction

Non-authorising. Move the empty-set-to-`NO_MANAGED_EXTENSIONS` handling into `join_extensions_csv` (or a `format_managed_extensions_csv` helper) in `policy.rs`, call it from both `CleanupPolicy::manifest_extensions_csv` and `ManifestRecoveryReason::describe`, and delete `describe_extension_set`.

#### Fix scope and preserved invariants

`manifest.rs` and `policy.rs`. Preserves exact `"(none)"` and CSV output in both manifests and mismatch warnings.

#### Required validation

`cargo test -p moth --lib build_system::output::tests::manifest_tests`.

#### Linked findings

None.

#### Resolution

Replaced `policy::join_extensions_csv` with `policy::format_managed_extensions_csv` handling the empty `NO_MANAGED_EXTENSIONS` (`"(none)"`) sentinel in `src/build_system/output/policy.rs`. Updated `CleanupPolicy::manifest_extensions_csv` and `ManifestRecoveryReason::describe` to call it, and deleted `describe_extension_set` from `src/build_system/output/manifest.rs`. Verified by independent read-only scoped review (`pass`) and targeted serial tests (`build_system::output::tests::manifest_tests`: 8/8, `build_system::build::tests::build_cleanup_tests`: 44/44).

### AUD-0239-F05: `BuildManifest::managed_extensions` clones `active_policy.managed_extensions` after proving equality and has zero production readers

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `BuildManifest` (`manifest.rs:161-165`) is `pub(crate)` and constructed only in `read_v4_build_manifest` (`manifest.rs:909-913`).
- `read_v4_build_manifest` returns `RecoverableWithOwner` at `manifest.rs:894-901` unless `manifest_managed_extensions == active_policy.managed_extensions`, then clones `active_policy.managed_extensions` into `BuildManifest.managed_extensions` at line 911.
- Production code reads only `manifest.owner` (`manifest.rs:235-236`) and `manifest.paths` (`manifest.rs:89, 301`).
- Across the repository, `BuildManifest::managed_extensions` is read only by `manifest_tests.rs:164` (`assert!(manifest.managed_extensions.is_empty())` after passing an empty policy) and constructed in test expectations (`build_cleanup_tests.rs:71, 1680`).

#### Counter-explanation tested

Keeping `managed_extensions` on `BuildManifest` mirrors the v4 manifest header for tests or future callers. This fails because `BuildManifest` is crate-private (`pub(crate)`), not a public SDK or serialization contract, and a `ManifestReadResult::Valid` value can exist only when the manifest's extension set already equals the caller's `active_policy.managed_extensions` — so the test assertion re-proves the `Valid` invariant rather than exposing an independent fact. Disproved if a production caller needed to inspect a valid manifest's extension set without already holding `active_policy`.

#### Violated contract or cost

Redundant retained/cloned state with zero production readers (`redundancy.md` sections 2-3). Low impact.

#### Root owner

`src/build_system/output/manifest.rs`.

#### Suggested correction

Non-authorising. Delete `BuildManifest::managed_extensions` and its clone at `manifest.rs:911`, and update the three test sites (`manifest_tests.rs:164`, `build_cleanup_tests.rs:71, 1680`).

#### Fix scope and preserved invariants

`manifest.rs`, `manifest_tests.rs`, `build_cleanup_tests.rs`. Preserves the `ManagedExtensionsMismatch` check and `RecoverableWithOwner` diagnostics.

#### Required validation

`cargo test -p moth --lib build_system::output::tests::manifest_tests` and `cargo test -p moth --lib build_system::tests::build_cleanup_tests`.

#### Linked findings

None.

#### Resolution

Removed `BuildManifest::managed_extensions` and its clone in `read_v4_build_manifest` (`src/build_system/output/manifest.rs`), keeping the equality check and `ManifestRecoveryReason::ManagedExtensionsMismatch` recovery path intact. Updated the three test sites in `src/build_system/output/tests/manifest_tests.rs` and `src/build_system/tests/build_cleanup_tests.rs`, keeping `html_active_extensions()` for mismatch assertions. Verified by independent read-only scoped review (`pass`) and targeted serial tests (`build_system::output::tests::manifest_tests`: 8/8, `build_system::build::tests::build_cleanup_tests`: 44/44).

### AUD-0239-F06: `remove_empty_dir_if_safe` in `manifest.rs` is a misleading single-caller forwarder to `fs::remove_dir`

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `manifest.rs:1420-1422` defines `fn remove_empty_dir_if_safe(path: &Path) -> io::Result<()> { fs::remove_dir(path) }`.
- Sole caller is `manifest.rs:1087` inside `remove_empty_parent_dirs`.

#### Counter-explanation tested

A wrapper can isolate a safety boundary or mock point. Here there is no mocking hook, no extra check, and no added context: `std::fs::remove_dir` already removes only empty directories, and all containment/explicit-directory safety checks live in `remove_empty_parent_dirs` above it. The `_if_safe` suffix misleadingly implies safety logic inside the wrapper. Disproved if the helper performed platform-specific checks or was called from multiple sites.

#### Violated contract or cost

Thin single-caller forwarder with misleading name (`redundancy.md` section 4). Low impact.

#### Root owner

`src/build_system/output/manifest.rs`.

#### Suggested correction

Non-authorising. Call `fs::remove_dir(&current)` directly at `manifest.rs:1087` and delete `remove_empty_dir_if_safe`.

#### Fix scope and preserved invariants

`manifest.rs` only. No behaviour change.

#### Required validation

`cargo test -p moth --lib build_system::tests::build_cleanup_tests`.

#### Linked findings

None.

#### Resolution

Inlined `remove_empty_dir_if_safe(&current)` directly as `fs::remove_dir(&current)` in `remove_empty_parent_dirs` and deleted the wrapper in `src/build_system/output/manifest.rs`, leaving all containment guards, explicit-directory checks and call timing unchanged. Verified by independent read-only scoped review (`pass`) and targeted serial tests (`build_system::build::tests::build_cleanup_tests`: 44/44).

## Checked and clean

- **`orchestrator.rs::write_project_outputs` -> `write_project_outputs_inner`** (`orchestrator.rs:41-55`): legitimate `timing_scope!` guard boundary so aggregate write timing covers every early `?` return.
- **`writer.rs::write_string_output`** (`writer.rs:722-728`, sole caller `writer.rs:684`): negligible 1-line `.as_bytes()` forwarder; kept local rather than filed.
- **`prepare_output_write` vs `prepare_output_cleanup`**: distinct ownership boundaries (destination/collision/manifest-file safety vs root safety/manifest load/owner conflict); the only overlap is `output_root` canonicalization noted under `AUD-0239-F02`.
- **`prepare_manifest_destination` (`writer.rs:351-394`) vs `validate_existing_destination` (`writer.rs:445-511`)**: distinct symlink semantics (`fs::symlink_metadata` forbidding symlinks/dirs at `.moth_manifest` vs `fs::metadata` following validated symlinks and permitting explicit directories) and distinct rejection reasons. Do not merge.
- **`reject_retained_path_conflicts` vs `remove_manifest_tracked_stale_artifacts`**: both reuse `inspect_stale_artifact` across distinct phases (preflight rejection before mutation vs post-emission removal).
- **Post-emission `canonicalize_output_path(output_root)` in `remove_manifest_tracked_stale_artifacts`** (`manifest.rs:724`): runs after `fs::create_dir_all(output_root)` and `emit_prepared_output_files` right before destructive `fs::remove_file`, and `remove_manifest_tracked_stale_artifacts` has direct test callers; not classified as redundant.
- **`write_build_manifest`** (`manifest.rs:568-636`): already parses each path once via `parse_native_relative_path` (`manifest.rs:580`); its collision check (`manifest.rs:595-609`) is a real boundary protecting against retained stale conflicts during cleanup failure or direct calls.
- **`read_v3_build_manifest` / `read_v4_build_manifest`**: distinct manifest format contracts; CRLF trimming and foreign-owner preservation are purposeful.
- **`ManifestReadResult::ForeignOwner::reason`**: explicitly asserted in `manifest_tests.rs:114, 141` and `build_cleanup_tests.rs:1016, 1048` to distinguish `Unreadable`, `UnsupportedVersion`, and `InvalidMetadata`.
- **`ManifestCleanupReport::{removed_paths, ignored_paths}`** (`manifest.rs:201, 203`): populated unconditionally in production and read only by `build_cleanup_tests.rs:378, 795-796, 1322, 1365`; intentional test-observability contract alongside `OutputWriteSummary`'s `#[cfg(test)]` methods.
- **`OutputWriteSummary`** (`writer.rs:584-645`): every production method is live (`emitted_paths`, `append_warning_messages`, `into_warning_messages`), and `#[cfg(test)]` accessors are used.
- **`is_dangerous_system_path` and Windows/Unix helpers** (`manifest.rs:1098-1416`): shared across both lanes via `reject_dangerous_output_root`; `protected_roots_for` avoids duplicating layout; `unix_system_root_matches` handles usr-merged Linux and macOS `/private`.
- **`invalid_manifest_metadata` / `invalid_manifest_metadata_with_owner`** (`manifest.rs:956-967`): concise local constructors used 3 and 5 times respectively.
- **Minor non-finding notes**: `validate_directory_output_root_safety` (`manifest.rs:405-412`) and `validate_single_file_output_root_safety` (`manifest.rs:448-455`) share a short canonicalize/dangling/dangerous-root preamble; `prepare_output_cleanup` checks `project_root.is_some()` twice (`manifest.rs:221, 230`); `inspect_stale_artifact` checks `current_paths.contains(stale_path)` before `current_paths.contains(&relative_path)` (`manifest.rs:663, 674`).

## Limitations

- Partial coverage of `build.output_publication`: covers `src/build_system/output/{manifest.rs,writer.rs,orchestrator.rs}` only; `output_path.rs`, `output_roots.rs`, `policy.rs`, `mod.rs`, `src/build_system/output/tests/**`, and `src/build_system/tests/build_cleanup_tests.rs` were read as boundary/caller evidence only, not audited for redundancy.
- Explicitly excluded: concurrent symlink containment, new platform APIs, top-level `src/build_system/utils.rs` layout (`AUD-0042-F06`), and implementation of any finding.
- Static source inspection only; no production or test files were modified. Validation on the audit-only tree is recorded separately at branch closeout.
