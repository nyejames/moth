# AUD-0052: Frontend path resolution style

- State: `complete`
- Kind: `Style`
- Area: `frontend.paths` - `src/compiler_frontend/paths/**` path normalization, resolution, module roots, dependency resolution, compile-time path bases, file references, resource identity and module resources. `const_paths/**` path-literal tokenization is excluded.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit.

## What was inspected

Read for style in full (module maps, principal types, every function's control flow):

- `src/compiler_frontend/paths/mod.rs`
- `src/compiler_frontend/paths/compile_time_paths.rs`
- `src/compiler_frontend/paths/path_normalization.rs`
- `src/compiler_frontend/paths/path_resolution.rs`. Walked the normal path of `resolve_dependency_to_source_file` → `resolve_dependency_as_compile_time_path` → `resolve_path_base` → candidate selection → boundary and case validation, plus the infrastructure paths in `logical_path_for_canonical_file` and the source-kind re-derivation.
- `src/compiler_frontend/paths/dependency_resolution.rs`. Walked the boundary error path and the case-mismatch path.
- `src/compiler_frontend/paths/module_roots.rs`
- `src/compiler_frontend/paths/file_references.rs`
- `src/compiler_frontend/paths/resource_identity.rs`
- `src/compiler_frontend/paths/module_resources.rs`
- `src/compiler_frontend/paths/path_syntax.rs` (stable table API, see Limitations)

Read as caller context, not audited:

- `src/build_system/create_project_modules/discovery_traversal.rs`, `discovery_provider_imports.rs`, `module_namespace/mod.rs` (selected functions), `file_reference_resolution.rs` (selected helpers), `compilation/single_file.rs` and `source_discovery.rs` (resolver construction)
- `src/compiler_frontend/headers/dependency_paths.rs`, `headers/types.rs` (`PreparedFileReferenceTable` rebind caller), `headers/public_exports.rs` (resolver callers), `source/database.rs` (logical-path callers)
- `src/compiler_frontend/compiler_messages/diagnostics/families/project_config.rs` and `ast/file_value_resolution.rs` (use of "compile-time path" vocabulary)
- `paths/tests/path_resolution_tests.rs` (selected), `paths/const_paths/*` (component rules only)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf`
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening text, `Architectural invariants`, `Physical reference resolution`, `Module roots and entry roles`, `Module-root-relative dependency clauses`
- `docs/compiler-data-layout-design.md`: `Authority and ownership`, `Genuine path interning`, `Path syntax table`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no `frontend.paths` row. No earlier Style coverage.
- `docs/roadmap/open-audit-findings.md`: AUD-0051 (Redundancy, same area) runs alongside this report. Overlapping problems are linked, and each problem is filed under only one kind.
- `docs/bug-reports.md` and `completed_audits_log.md`: nothing for this area.
- No active plan under `docs/roadmap/plans/` touches `compiler_frontend/paths`.

## Findings

### AUD-0052-F01: Dependency-resolution names carry the file-value "compile-time path" vocabulary and retired alternatives

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction - compile_time_paths.rs holds only the dependency base enum while 'compile-time path' names file values in the diagnostic and AST lanes, and discovery_provider_imports.rs:249-258 labels a module-root base EntryRoot whereas resolve_path_base uses the real entry_root for the same label; the new_with_module_roots call-site count now notes that one of the five non-test-directory callers is in the cfg(test) moth_template module.

#### Evidence

- In the diagnostic and AST lanes, "compile-time path" names file values: `InvalidCompileTimePathReason` / `InvalidCompileTimePathCode` (`compiler_messages/diagnostics/families/project_config.rs:34-58`) and `ResolvedFileReferenceFailure::InvalidCompileTimePath` (`paths/file_references.rs:176`, consumed at `ast/file_value_resolution.rs:47-48`). Dependency failures use the separate `InvalidImportPathReason`.
- The dependency resolver nonetheless uses the same term:
  - The module `paths/compile_time_paths.rs` holds only `CompileTimePathBase`. Its own header (`:1-5`) says file-value resolution moved to Stage 0 and "this module retains only the semantic base used while resolving source dependencies".
  - `path_resolution.rs:314` `resolve_dependency_as_compile_time_path` resolves only dependency clauses and emits only import diagnostics.
  - `paths/mod.rs:4` advertises "compile-time path bases (`compile_time_paths`)".
- `CompileTimePathBase::EntryRoot` is documented "Fell through to the configured `entry_root`" (`compile_time_paths.rs:14-15`). However, `build_system/create_project_modules/discovery_provider_imports.rs:249-258` builds `kind: CompileTimePathBase::EntryRoot` with `root: module_root`, a module-root base, as the comment at `:247-249` explains. The label and the value disagree.
- `ProjectPathResolver::new_with_module_roots` (`path_resolution.rs:65`) is the only constructor. There is no `new` from which "with module roots" would distinguish it. All 36 call sites use it. Five sit outside test directories, and one of those (`projects/html_project/moth_template/bundle.rs:125`) is in a `#[cfg(test)]` module, so four are production callers.

#### Counter-explanation tested

- *"Compile-time path" is a broad umbrella for any authored `@path`.* The diagnostic families and AST draw a hard line: compile-time path means a file value, and import path means a dependency. The resolver crosses that line. A reader searching for compile-time path handling lands in dependency code that never produces a compile-time-path diagnostic.
- *Renames are churn.* The names mislead at the exact boundary the module docs call out ("without letting dependency semantics, path literal values, and structural output pieces collapse into one implementation path", `mod.rs:9-10`). The mislabelled `EntryRoot` base also drives `validate_dependency_boundary`'s reason selection (`dependency_resolution.rs:73-78`). A maintainer reasoning from the name would expect entry-root containment where module-root containment is applied.

#### Violated contract or cost

Style guide `Naming`: "Functions should be self-describing" and "Names follow the actual stage and responsibility after a move" (Style checklist §2). Each misleading name costs a cross-file trace to discover that the code is dependency-only, or that `EntryRoot` means "default unprefixed base".

#### Root owner

`src/compiler_frontend/paths/` (`compile_time_paths.rs`, `path_resolution.rs`, `mod.rs`).

#### Suggested correction

Non-authorising. Move the base-kind enum into `dependency_resolution.rs` beside `DependencyPathBase` as a dependency-named type, for example `DependencyBaseKind { SourcePackageRoot, ModuleOrEntryRoot }`, after AUD-0051-F01 removes `RelativeToFile`. Delete `compile_time_paths.rs`. Rename `resolve_dependency_as_compile_time_path` (or fold it, see AUD-0051-F04) and `new_with_module_roots` to plain `new`. Update the `mod.rs` map.

#### Fix scope and preserved invariants

Pure renames and a type move. Preserve escape-reason selection (`EscapesSourcePackageRoot` vs `EscapesProjectRoot`) and package-prefix skipping in case validation.

#### Required validation

`cargo check` and the `compiler_frontend::paths` and discovery unit tests.

#### Linked findings

AUD-0051-F01 (deletes `RelativeToFile`), AUD-0051-F04 (method layering).

### AUD-0052-F02: The `paths` module map is incomplete, and `path_normalization.rs` mixes four unrelated responsibilities

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - paths/mod.rs:3-7 maps eight of ten children (omitting dependency_resolution and path_syntax), and path_normalization.rs mixes hidden-directory policy, dependency candidate enumeration used only by path_resolution.rs, PathId relative predicates and filesystem joins under a header that promises 'public path values' it never returns.

#### Evidence

`src/compiler_frontend/paths/mod.rs:3-7` lists eight children as the "frontend module map". It omits `dependency_resolution`, which holds boundary and case validation and the resolution error type, and `path_syntax`, the source-owned path table that the data-layout authority names as a primary structure. Ten modules are declared at `:15-24`. The map also does not say which children Stage 0 consumes and which AST consumes, although `:8` claims that crossing as the reason for the module.

`src/compiler_frontend/paths/path_normalization.rs` is described as "Low-level Moth path normalization helpers ... translate already-tokenized `PathId` components into filesystem candidate paths and public path values" (`:1-5`). It actually holds four independent concerns with different consumers:

1. Source-discovery hidden-directory policy: `directory_name_is_hidden`, `path_has_hidden_component_below` (`:13-37`). Consumed by `source_tree_index.rs`, `file_reference_resolution.rs`, `dependency_resolution.rs` and `moth_template/input.rs`. This is a discovery rule, not normalization.
2. Dependency candidate enumeration and its types: `DependencyCandidate`, `DependencyCandidateSupport`, `candidate_dependency_files_for_source_kinds`, `add_source_kind_candidates`, `with_extension` (`:39-58`, `:120-191`). Consumed only by `path_resolution.rs`. Includes reserved-config filtering and parent-fallback policy.
3. `PathId` relative-marker predicates `dependency_contains_dotdot`, `is_relative_dependency_path` (`:60-87`), which AUD-0051-F01/F02 show are redundant.
4. Filesystem joins `join_and_normalize_path`, `join_and_normalize_components` (`:89-118`).

No function in the file returns a "public path value" as the header claims. `path_resolution.rs:422-424` adds a decorative banner ("Shared resolution helpers") over two private methods, which the style guide's landmark rule discourages.

#### Counter-explanation tested

- *Small helpers can share a low-level file.* The style guide asks files to group "coherent tasks" and the module entry to map responsibilities (`Code style and organisation`). Here a reader looking for the hidden-source rule or candidate fallback policy has no name to follow. The hidden-directory rule also gets copied inline elsewhere (AUD-0051-F03, AUD-0039-F02), which is a symptom of its non-obvious home.
- *Splitting creates more tiny files.* The proposal moves code into existing owners. Candidate enumeration goes to `dependency_resolution.rs`, its only consumer domain. After AUD-0051-F01/F02 the predicates disappear. What remains (hidden policy plus join) can be renamed for what it is, with no new module.

#### Violated contract or cost

Style guide: "A reader should understand the module's responsibilities and important files by opening `mod.rs` first". Style checklist §2: names follow actual responsibility. The cost is navigation. The discovery-exclusion rule and dependency fallback policy hide behind a "normalization" name, and two of ten children are absent from the map.

#### Root owner

`src/compiler_frontend/paths/mod.rs` and `path_normalization.rs`.

#### Suggested correction

Non-authorising. Move candidate enumeration and its types into `dependency_resolution.rs` (or keep them private to `path_resolution.rs`). Rename the remaining file for its retained role, for example `source_visibility.rs` holding the hidden-directory policy, with the join beside its one caller. Rewrite `mod.rs` to list every child with its consumer (Stage 0, headers or AST). Drop the banner.

#### Fix scope and preserved invariants

Code moves and doc updates only. Keep `directory_name_is_hidden` `pub(crate)` for its build-system callers. Update `index.md` if file names change.

#### Required validation

`cargo check`, targeted `paths` and discovery tests.

#### Linked findings

AUD-0051-F01, AUD-0051-F02, AUD-0051-F03.

### AUD-0052-F03: Dependency validation has a pass-through split, unused parameters and repeated base canonicalisation

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - validate_dependency_boundary only canonicalizes and forwards to a single-caller inner function with an unread _path_fork, validate_dependency_case_sensitivity repeats the same uncommented canonicalize fallback for the same base, and PreparedFileReferenceTable::rebind_source_identity ignores _logical_path passed by its only caller (headers/types.rs:2101).

#### Evidence

- `src/compiler_frontend/paths/dependency_resolution.rs:50-64` `validate_dependency_boundary` only canonicalizes `base.root` and forwards to the private `validate_dependency_boundary_against_base` (`:65-105`), which has no other caller. That function takes `_path_fork: &PathInternerFork` (`:70`), which is never read, and `base_kind: &CompileTimePathBase` by reference although the caller already holds the whole `DependencyPathBase`.
- `validate_dependency_case_sensitivity` (`:111-184`) canonicalizes the same `base.root` again (`:119`). Both sites use `fs::canonicalize(&base.root).unwrap_or_else(|_| base.root.clone())`, a silent fallback the style guide asks to justify ("Use fallback values only when the contract explicitly calls for them"). Neither site comments on why a failed canonicalization is safe to ignore. The two calls run back to back for one dependency (`path_resolution.rs:409-417`), and the external caller `discovery_provider_imports.rs:284` repeats the pattern.
- `src/compiler_frontend/paths/file_references.rs:60` `PreparedFileReferenceTable::rebind_source_identity(&mut self, file_id: SourceId, _logical_path: PathId)` ignores its second parameter. Its only caller, `headers/types.rs:2101`, passes `final_logical_path` for nothing.

#### Counter-explanation tested

- *The split lets other callers reuse the canonicalizing wrapper.* There are two external callers of `validate_dependency_boundary` (`path_resolution.rs:409` and `discovery_provider_imports.rs:284`), and both could pass a base that is already canonical. The private inner function exists only to receive the canonicalized value plus an unused fork.
- *Unused parameters keep signatures uniform with siblings.* `rebind_source_identity` siblings (`path_syntax.rs:274`, `tokenizer/storage.rs:1056`) take only the `SourceId`. The extra argument breaks uniformity rather than providing it.
- *The fallback is deliberate.* That may be so, since a non-existent base root cannot contain anything. But the reader has to infer it, and in practice the dependency target already canonicalized under it. Canonicalising once with an explained fallback, or storing the canonical root in `DependencyPathBase`, makes the rule visible.

#### Violated contract or cost

Style guide: "Prefer direct data and control flow when another layer adds no invariant" and "Avoid leaving unused variables". Style checklist §3: tiny helpers whose navigation exceeds their benefit. Readers must check whether `_path_fork` and `_logical_path` were meant to do something. Two silent canonicalize fallbacks express one policy in two places.

#### Root owner

`src/compiler_frontend/paths/dependency_resolution.rs` and `file_references.rs`.

#### Suggested correction

Non-authorising. Canonicalize the base once where `DependencyPathBase` is chosen, or carry a canonical root field, with a comment on the fallback. Merge `validate_dependency_boundary_against_base` into `validate_dependency_boundary`, drop `_path_fork` and pass the base by reference. Drop `_logical_path` from `PreparedFileReferenceTable::rebind_source_identity` and its caller.

#### Fix scope and preserved invariants

Preserve diagnostic order (escape, reserved config, hidden directory, then case), the root exemption for hidden checks, and the `InfrastructureFailure` lane for non-UTF-8 canonical components.

#### Required validation

`cargo check`, `compiler_frontend::paths` tests and the provider-import discovery tests.

#### Linked findings

AUD-0051-F04.

## Checked and clean

- `path_resolution.rs::resolve_dependency_as_compile_time_path` (`:314-420`) reads as a named sequence. It runs reserved-spelling, extension and parent checks, then base selection, join, candidate enumeration, ambiguity, missing target, support, canonicalization and validation, each failure with a typed `imports::*` constructor. Its layering is covered by AUD-0051-F04, not filed again here.
- `source_package_for_file` (`:117-142`) is an explicit loop with a named `should_replace` decision instead of a clever `max_by`, which suits its tie-break rule.
- `logical_path_for_canonical_file` keeps the infrastructure lane correct and renders host paths with `portable_path_text`, as `AGENTS.md` requires.
- `module_roots.rs` has a small private `ModuleRootId` index, deterministic sort, and lookups that return borrowed data where possible. `module_root_for_file` returns an owned `PathBuf`, which costs a clone but keeps callers simple. Not filed.
- `file_references.rs` uses enums for meaningful states (`PreparedFileReferenceClass`, `ResolvedFileReferenceOutcome`, `ResolvedFileReferenceFailure`) rather than flags, and documents why failures stay as facts instead of built diagnostics. `class_accepts_outcome` is grouped by class with no cross-cutting booleans.
- `resource_identity.rs` and `module_resources.rs` have clear module headers stating ownership and exclusions, named constructors (`module_owned`, `from_portable_spelling`) and fallible boundaries on the infrastructure lane.
- `path_syntax.rs` follows the data-layout authority's table shape, and its `compiler_bug!` and `InfrastructureFailure` lanes are separated with stated reasons.
- Diagnostics in the area are built through typed family constructors (`imports::*`) with `PathId` facts, not pre-rendered prose.

## Limitations

- `const_paths/**` (path-literal tokenization) is excluded by the sweep brief because the syntax migration will rewrite it. Its module name, which suggests const evaluation for what is a tokenizer component grammar, was noted but not filed for the same reason.
- `path_syntax.rs` row construction is tokenizer-driven and may change with the migration. Only the table API was reviewed.
- Test files were read only as caller evidence. Test style is not covered.
- No builds, `cargo clippy` or tests were run.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened `paths/mod.rs`, `compile_time_paths.rs`, `path_normalization.rs`, `path_resolution.rs` (`resolve_path_base`, the resolution sequence and constructor), `dependency_resolution.rs` and `file_references.rs`, the `EntryRoot` construction in `discovery_provider_imports.rs`, and searched callers of `new_with_module_roots`, `validate_dependency_boundary`, `validate_dependency_boundary_against_base`, the candidate-enumeration items and every `rebind_source_identity` call.
- Result: 2 confirmed (F02, F03), 1 confirmed with correction (F01, call-site count), 0 rejected.
- Limitation: static verification only. No builds, clippy or tests were run.
