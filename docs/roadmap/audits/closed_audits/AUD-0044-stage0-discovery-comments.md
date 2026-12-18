# AUD-0044: Stage 0 discovery comments

- State: `complete`
- Kind: `Comments`
- Area: `build.stage0.discovery` - Stage 0 source discovery and loading in `src/build_system/create_project_modules/`: `source_discovery.rs`, `source_discovery_error.rs`, every `discovery_*.rs`, `source_tree_index.rs`, `source_loading.rs`, `source_package_discovery.rs`, `provider_sources.rs` and `project_roots.rs`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit.` Each comment claim was checked against the current code and the routed authorities. Behaviour was not confirmed by execution.

## What was inspected

Read in full, including every module header, doc comment and inline comment:

- `src/build_system/create_project_modules/source_discovery.rs`
- `src/build_system/create_project_modules/source_discovery_error.rs`
- `src/build_system/create_project_modules/discovery_traversal.rs`
- `src/build_system/create_project_modules/discovery_finalization.rs`
- `src/build_system/create_project_modules/discovery_identity_rebind.rs`
- `src/build_system/create_project_modules/discovery_missing_source_load.rs`
- `src/build_system/create_project_modules/discovery_owned_source.rs`
- `src/build_system/create_project_modules/discovery_provider_imports.rs`
- `src/build_system/create_project_modules/provider_sources.rs`
- `src/build_system/create_project_modules/source_tree_index.rs`
- `src/build_system/create_project_modules/source_loading.rs`
- `src/build_system/create_project_modules/source_package_discovery.rs`
- `src/build_system/create_project_modules/project_roots.rs`

Context read to verify claims, not audited:

- `src/build_system/create_project_modules/mod.rs` (module map)
- `src/build_system/create_project_modules/module_identity.rs` (`from_records`, `nearest_module_for_directory`)
- `src/build_system/create_project_modules/project_structure_diagnostics.rs`
- `src/build_system/create_project_modules/source_preparation.rs` lines 40-190
- `src/build_system/create_project_modules/compilation/single_file.rs` lines 400-480
- `src/build_system/create_project_modules/module_inventory.rs` and `module_namespace/mod.rs` call sites of `owned_source_indices`
- `src/compiler_frontend/paths/path_resolution.rs` (`ProjectPathResolver` fields)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full, including `Comments as reading landmarks` and `Code style and organisation`).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`.
- `docs/build-system-design.md`: opening text, `Architectural invariants`, `Source indexing and source sets`, `Prepared-source orchestration`, `Project and package topology > Module roots and entry roles`.
- `docs/compiler-design-overview.md`: opening text, `Architectural invariants`, `Module compilation input`, `Four reference classes`, `Source-kind adapters`.
- `docs/compiler-data-layout-design.md`: `Source identity and database > SourceId` and `Private discovery finalization`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md` row `build.stage0` (Performance 2026-08 AUD-0002, partial, stale). No Comments coverage exists for this area.
- `AUD-0002-F05` (closed) corrected three comments that described parallel or cached Stage 0 behaviour as reachable from the directory path (`module_preparation.rs`, `module_inventory.rs`, `source_loading.rs:30-32`). F02 below concerns two further comments of the same class in `source_discovery.rs` and `discovery_missing_source_load.rs` that F05 did not list.
- `docs/roadmap/open-audit-findings.md`: no open finding for this area.
- `docs/bug-reports.md`: no comment-related entry for these files.
- `AUD-0043` (Redundancy, same area, this sweep). AUD-0043-F02 proposes deleting `DependencyPolicy` and the traversal's mirror enums. Their stale "policy" and "shared BFS" prose is recorded below as F05 and linked, so a single fix can settle both.

## Findings

### AUD-0044-F01: Source-ownership comments say only normal or support roots own sources, but entry-only modules own them too

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - module records are pushed for any present root including entry-only (`source_tree_index.rs:1094-1121`) and ownership uses the nearest record, so the three "normal or support root" comments are false, and the dangling "The" at `:2041` is present.

#### Evidence

Three doc comments state the ownership rule as "nearest containing normal or support root":

- `source_tree_index.rs:579-580` (`SourceTreeIndex::discover`): "each recognized candidate is classified under its nearest containing normal or support root".
- `source_tree_index.rs:1410-1411` (`owned_source_indices`): "Every recognized compiler source or provider-owned file whose nearest containing normal or support root is this module".
- `source_tree_index.rs:2038-2039` (`classify_owned_sources`): "classifies every recognized candidate under its nearest containing normal or support root".

The code does something else. `discover_for_boundary` pushes a `DiscoveredModuleRecord` whenever a directory has any root, including an entry-only one (`:1094-1121`). `ModuleIdentityTable::from_records` indexes every record in `by_root_directory` (`module_identity.rs:225-232`). `classify_owned_sources` assigns ownership through `nearest_module_for_directory` (`source_tree_index.rs:2087`), which walks that complete table (`module_identity.rs:280-289`). An entry-only directory therefore owns its helpers. That matches `build-system-design.md` (`Module roots and entry roles`: "An entry-only directory is a valid module", and owned sources are those "whose nearest root is the module").

The same `classify_owned_sources` doc also contains a broken sentence at `:2041-2043`: "Unrooted internal subdirectories stay owned by their nearest ancestor module. The / Recognized candidates with no enclosing module root become ...". A dangling "The" joins two sentences.

#### Counter-explanation tested

- *"Normal or support" might mean "importable surface" rather than ownership.* The sentences describe source classification and the owned-index set, not import authority. The synthetic reserved-root walk (`:2477`) deliberately distinguishes facade claims from entry-only privacy, but that is a separate rule with its own correct comment.
- *Entry roles might have been folded into "normal" in older terminology.* Current code and design use three distinct roles (`ModuleRootRole::{Normal, Support, Entry}`), and the stats at `:981-986` count them separately.

#### Violated contract or cost

Style guide `Comments as reading landmarks`: "Keep comments aligned with the current design when code moves or behaviour changes." A maintainer who trusts these comments could filter ownership by facade role, or treat an entry-only module's helpers as unrooted. That would break helper ownership, orphan attribution and the `ProjectModuleGraph` invariant that owned rows are never unrooted (`project_module_graph.rs:506-512`).

#### Root owner

`source_tree_index.rs`.

#### Suggested correction

Non-authorising. Replace "normal or support root" with "nearest rooted directory (any present `@mod`, `@package` or `@entry` root)" at the three sites, and repair the broken sentence.

#### Fix scope and preserved invariants

Comment text in `source_tree_index.rs` only.

#### Required validation

Documentation-only. Re-read against `classify_owned_sources` and `module_identity.rs`. Formatting check.

#### Linked findings

None.

### AUD-0044-F02: The parallel missing-source threshold comments describe project and module workloads that only the synthetic single-file lane reaches

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `load_missing_sources` has one production caller (`discovery_finalization.rs:484`), reached only from the synthetic traversal, while the threshold comments speak of projects and modules.

#### Evidence

- `source_discovery.rs:94-97` (`STAGE0_PARALLEL_SOURCE_LOAD_MIN_FILES`): "Minimum cache-miss count before Stage 0 uses Rayon for raw source loading. The threshold keeps tiny projects and mostly-cached modules on the cheaper serial path while still letting markdown-heavy modules overlap independent filesystem reads."
- `discovery_missing_source_load.rs:1-8` (module header): "small projects and mostly-cached modules stay serial, while markdown-heavy modules overlap filesystem reads".

`load_missing_sources` has exactly one production caller, `finalize_reachable_files` (`discovery_finalization.rs:484`). That function is reached only from `traverse_reachable_source_files`, the synthetic single-file BFS. `discovery_traversal.rs:1-8` and `:220-221` state that directory projects never run it. Directory and package boundaries load selected sources through `SelectedSourceTextMap::load` (`source_loading.rs:214-235`) in the module walk, which never consults this threshold. The comments name "projects" and "modules" as if any Stage 0 boundary could take the parallel path.

#### Counter-explanation tested

- *"Projects" might loosely mean "single-file compilations".* A single-file compilation has one synthetic module, so "mostly-cached modules" and "markdown-heavy modules" (plural, per-module) cannot refer to it. This is the same pattern AUD-0002-F05 recorded: a capability that exists but is unreachable from the workload the comment names.
- *AUD-0002-F05 already fixed this.* Its correction covered `source_loading.rs:30-32`, `module_preparation.rs` and `module_inventory.rs`. These two sites were not in its evidence list and still carry the directory-sounding wording.

#### Violated contract or cost

Style guide: keep comments aligned with current behaviour. Comments checklist: "Comments promising ... caching ... that the code no longer provides." AUD-0002 records that this kind of wording sent a performance audit looking for directory-path parallelism that did not exist.

#### Root owner

`source_discovery.rs` and `discovery_missing_source_load.rs`.

#### Suggested correction

Non-authorising. Scope both comments to "content sources (`.mtf`/`.md`) that the synthetic single-file traversal did not prepare". Name directory and package boundaries as using `SelectedSourceTextMap` instead.

#### Fix scope and preserved invariants

Comment text only.

#### Required validation

Documentation-only. Verify that `load_missing_sources` still has the single caller.

#### Linked findings

AUD-0043-F06 (same loader, structural duplication).

### AUD-0044-F03: `SourcePackageBoundaryIndexes` says each `SourceTreeIndex` owns dense `SourceId`s, which the index explicitly does not

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `source_package_discovery.rs:40-42` says each index owns dense `SourceId`s, contradicting `SourceRecordIndex`'s own doc (`source_tree_index.rs:270-273`).

#### Evidence

`source_package_discovery.rs:40-42`: "Each index owns its own stable package identity, dense `SourceId`s, `ModuleId`s and ownership tables; raw IDs never cross boundaries."

`SourceTreeIndex` holds no `SourceId` for its rows. `SourceRecordIndex` is documented as "a Stage 0 table position, not a compiler source identity. The compiler assigns the boundary's `SourceId` after the rows are registered" (`source_tree_index.rs:270-273`). `ClassifiedSource` says "No compiler `SourceId` is assigned in this Stage 0 pass" (`:440-442`), and `discover_package`'s own doc says "compiler `SourceId`s are assigned later by that boundary's `SourceDatabase`" (`:625-626`). The data-layout authority places final ID assignment in the boundary `SourceDatabase` registration (`Source identity and database > SourceId`). The only `SourceId` the index stores is the optional config source ID, and package boundaries never have one (`:633`).

`source_tree_index.rs:2129` ("before assigning dense `SourceId`s") is accurate in context. It names a later step, not index ownership.

#### Counter-explanation tested

- *"Owns" might mean "determines the order of".* The sentence lists `SourceId`s beside identities and tables the index stores, and the following clause ("raw IDs never cross boundaries") treats them as held values. A reader would infer that `SourceTreeIndex` can map a row to a `SourceId`, which it cannot without the boundary database.

#### Violated contract or cost

The comment contradicts the owning type's documentation and the data-layout split between Stage 0 rows and compiler source slots. A maintainer might look for, or add, `SourceId` storage in the index, which would create a second source-identity owner. `AGENTS.md` ("Each semantic fact has one owner") and the data-layout authority forbid that.

#### Root owner

`source_package_discovery.rs`.

#### Suggested correction

Non-authorising. Say each index owns its stable package identity, dense `SourceRecordIndex` rows, `ModuleId`s and ownership tables, and that the boundary's `SourceDatabase` assigns `SourceId`s from those rows.

#### Fix scope and preserved invariants

Comment text only.

#### Required validation

Documentation-only.

#### Linked findings

None.

### AUD-0044-F04: The discovery module map omits seven child files and still calls `source_loading` "raw file I/O"

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `source_discovery.rs` mounts seven `#[path]` children that neither its header nor `mod.rs` names, and both `mod.rs:23` and the `source_loading.rs` header still say only "raw file I/O".

#### Evidence

- `source_discovery.rs:72-85` mounts seven child modules through `#[path]`: `discovery_finalization`, `discovery_identity_rebind`, `discovery_missing_source_load`, `discovery_owned_source`, `discovery_provider_imports`, `discovery_traversal` and `provider_sources`. Its module header (`:1-11`) names none of them. It does not say that `source_discovery.rs` acts as the entry point of a multi-file module.
- The structural map in `mod.rs:5-41` lists `source_discovery` as one file, and none of the seven children appear anywhere in it. A reader opening `mod.rs` sees `discovery_*.rs` and `provider_sources.rs` as unlisted siblings of `mod.rs` on disk, with no hint that they are submodules of `source_discovery`.
- `mod.rs:23` describes `source_loading` as "raw file I/O", and `source_loading.rs:1-4` says "Raw file I/O for Moth source files. Reads source file content from disk." The file now also owns read-failure classification (`SourceReadError`, `classify_source_read_error`), registered-slot conversion (`registered_source_read_error`, `retained_source_error`, `read_registered_source`), the selected-source cache with its retention into `SourceDatabase` and capacity bookkeeping (`SelectedSourceTextMap`, `:161-345`), and shipped-package damage classification (`:347-391`). Callers in `bundle.rs`, `compilation.rs`, `module_preparation.rs` and `source_tree_index.rs` depend on those responsibilities.

#### Counter-explanation tested

- *`mod.rs` might be outside this area.* The map entry describes area files, and the style guide requires the multi-file entry point to explain file roles. Because `source_discovery.rs` is that entry point for its children, the missing child map belongs to this area. The `mod.rs` line is the same fact one level up.
- *The file names might be self-explanatory.* Names such as `discovery_identity_rebind` do not reveal that they serve only the synthetic traversal lane, while `discovery_owned_source` and `discovery_provider_imports` also serve directory and package boundaries. That lane split is the non-local fact a reader needs.

#### Violated contract or cost

Style guide `Code style and organisation`: "A reader should understand the module's responsibilities and important files by opening `mod.rs` first. Its documentation should explain structure and data flow." Comments checklist: "Headers explain purpose and relevant neighbours." A newcomer cannot find the owner of finalization, identity rebinding or provider staging from either map, and the `source_loading` description hides the cache that directory discovery depends on.

#### Root owner

`source_discovery.rs` header and `source_loading.rs` header. The `mod.rs` map lines are the shared navigation surface.

#### Suggested correction

Non-authorising. Add a short child-file map to the `source_discovery.rs` header that marks synthetic-only versus shared children. Mention the children (or "and its `discovery_*` children") in the `mod.rs` map. Widen the `source_loading` header and map line to cover read classification and the selected-source cache.

#### Fix scope and preserved invariants

Comment text only. Update `index.md` only if the file layout changes.

#### Required validation

Documentation-only.

#### Linked findings

None.

### AUD-0044-F05: Synthetic traversal comments describe a configurable "policy" and a "shared BFS" that no longer exist

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the header and `DependencyPolicy`/`DependencyPolicyAction` docs describe a shared, customisable BFS that only the synthetic lane runs with one policy; correctly sequenced after AUD-0043-F02.

#### Evidence

- `discovery_traversal.rs:1-8` (header): "`discover_reachable_source_files` runs the shared BFS over dependency paths. The provider-capable path owns external-provider resolution; the shared BFS owns queue handling ...". Directory discovery never runs the BFS (same header, `:6`), so nothing shares it.
- `:87-94` (`DependencyPolicy`): "Stage 0 dependency policy that customizes the shared reachable-file traversal." The enum has one variant (`:95-100`), so it customizes nothing.
- `:79` (`DependencyPolicyAction`): "Action a traversal policy wants the shared BFS to take".

#### Counter-explanation tested

- *These might describe an intended extension point.* No plan or second implementation exists. The comments read as history from a multi-policy design. AUD-0043-F02 records the structure as redundant, and deleting it would delete these comments. The finding stays separate in case triage keeps the structure. The comments would then still need correcting.

#### Violated contract or cost

Comments checklist: "Descriptions of deleted passes, renamed types, old paths ... or ownership that moved." A reader looks for other policies and other BFS users that do not exist.

#### Root owner

`discovery_traversal.rs`.

#### Suggested correction

Non-authorising. If AUD-0043-F02 is accepted, these comments go with the deleted types. Otherwise describe the single synthetic traversal and the provider decision it shares with directory discovery through `resolve_structural_provider_reference`.

#### Fix scope and preserved invariants

Comment text only, or none if AUD-0043-F02 removes the code first.

#### Required validation

Documentation-only.

#### Linked findings

AUD-0043-F02. Sequence after it.

### AUD-0044-F06: Two doc comments describe the wrong item

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the doc on `SyntheticDependencyResolution` opens with a resolver paragraph belonging to the undocumented `resolve_via_filesystem`, and `eligible_single_file_entry` claims to mirror itself (it is the single-file scan's classifier).

#### Evidence

- `discovery_traversal.rs:565-575`. The doc comment on `enum SyntheticDependencyResolution` begins with a paragraph that belongs to a resolver function: "Resolve an ordinary source clause within the bounded synthetic consumer. Registered package clauses have already produced separate provider edges, so this lane only queues consumer-owned source ... A local file below a reserved package root is refused in this lane". The enum's own doc follows at `:570`. The paragraph describes `resolve_via_filesystem` (`:749-787`) together with the reserved-root refusal in `process_reachable_authored_dependency` (`:675-693`). `resolve_via_filesystem` has no doc comment of its own. Rustdoc renders both paragraphs as one description of the enum.
- `source_tree_index.rs:2287-2289`. `eligible_single_file_entry` "applies the same listed-type, alias and skip-policy rules as the bounded single-file scan". That function *is* the bounded single-file scan's classifier (called from `single_file_namespace_inventory` at `:1197`, `eligible_child_directories` and `reserved_root_directory_claim`). The rules it mirrors are the directory traversal's in `discover_for_boundary` (`:715-725`, `:748-766`), which its own inline comment at `:2300` calls "As in the traversal".

#### Counter-explanation tested

- *The first paragraph might intentionally describe the enum's role.* The enum is a cached resolution record. It does not "resolve", "queue" or "refuse". The text has lost its function, most likely in a move.
- *"Bounded single-file scan" might name a different, older scan.* No other bounded single-file scan exists in the area, and the inline comment two lines below names the comparison target correctly.

#### Violated contract or cost

Comments checklist: comments must describe the code they sit on. A reader of `resolve_via_filesystem` gets no intent, and a reader of the enum gets resolver policy. The `eligible_single_file_entry` doc gives no reference point for the rule it must stay aligned with.

#### Root owner

`discovery_traversal.rs` and `source_tree_index.rs`.

#### Suggested correction

Non-authorising. Move the first paragraph onto `resolve_via_filesystem`, adjusting its reserved-root sentence to point at the caller that enforces it. Change "as the bounded single-file scan" to "as the directory traversal in `discover_for_boundary`".

#### Fix scope and preserved invariants

Comment text only.

#### Required validation

Documentation-only.

#### Linked findings

None.

### AUD-0044-F07: The `source_discovery_error` header lists two failure lanes, omitting producer-captured `Premerge` failures

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the header says discovery fails "in two different ways" while `SourceDiscoveryError` has four variants, `Premerge` among them; low impact as stated.

#### Evidence

`source_discovery_error.rs:3-12`: "Source discovery can fail in two different ways: source-level diagnostics ... filesystem or tooling failures before a stable source representation exists." It then adds finalized failures. `SourceDiscoveryError` (`:61-68`) has four variants. `Premerge(PreparedFailure)`, which the enum doc describes as "Diagnostics captured by their producer, including external import providers", is absent from the header. Infrastructure failures are also not limited to "before a stable source representation exists": `discovery_finalization.rs` raises them after final registration (`:58-64`, `:469-476`, `:520-628`), and `finish_discovery_source_owner` pairs them with a finished database.

#### Counter-explanation tested

- *The enum doc (`:55-60`) lists all four lanes correctly, so the header may be redundant rather than wrong.* The header is the first thing a reader sees and states a count ("two different ways") that is false. Its timing claim about infrastructure failures is also false. Either fix the header or cut it back to purpose and defer to the enum doc. Low impact.

#### Violated contract or cost

Style guide: module headers explain responsibility and must stay aligned with the code. A reader might route a provider's captured failure through the diagnostic or infrastructure lane and lose its own prepared batch.

#### Root owner

`source_discovery_error.rs`.

#### Suggested correction

Non-authorising. Name the four lanes once (or point to the enum doc) and drop the "before a stable source representation exists" qualifier.

#### Fix scope and preserved invariants

Comment text only.

#### Required validation

Documentation-only.

#### Linked findings

None.

## Checked and clean

- **Module headers** are present on every audited file. The headers of `discovery_owned_source.rs`, `discovery_provider_imports.rs`, `discovery_identity_rebind.rs`, `provider_sources.rs`, `source_package_discovery.rs` and `project_roots.rs` match their current responsibilities.
- **Finalization and identity comments** (`discovery_finalization.rs`, `discovery_identity_rebind.rs`, `CollectedReachableInputs`, `ReachableTraversalOutcome`) accurately describe the provisional-to-final barrier required by `compiler-data-layout-design.md` (`Private discovery finalization`), including the ordering of snapshot retention before fallible rebinding.
- **`source_loading.rs` item docs** (`read_source_code`, `classify_source_read_error`, `SelectedSourceTextMap`, `classify_selected_source_read`, `io_kind_indicates_damaged_install`) match the code. The Rayon reference at `:48-49` is correctly scoped to missing-source loads after AUD-0002-F05. Only the header (F04) is narrow.
- **`provider_sources.rs`** registrar comments (existing slot versus provisional range, no second read, builder return before diagnostic capture) are accurate. `PROVIDER_SOURCE_ID_BASE`'s rationale is sound.
- **`discovery_provider_imports.rs`**: comments on cache membership upgrade, portable logical keys, backslash handling in `source_file_logical_path`, and the provider container boundary match the code.
- **`source_tree_index.rs` traversal landmarks** (listed-type syscall avoidance, symlink classification by destination, config alias exclusion, root-marker closed vocabulary, collision checks, damaged shipped-package lanes, single-file inventory and reserved-root walk rationale) are accurate and explain non-local intent well. `module_identities()` correctly names `project_roots` as the graph builder.
- **`ResolvedDependencyEdge` and `ResolvedSourcePackageDependency` route comments** correctly explain why the route travels on the edge.
- **Invariant-backed `expect`s**: `discovery_traversal.rs:429` and `provider_sources.rs:74` are locally evident. `discovery_finalization.rs:44` duplicates a fallible check and is recorded as AUD-0043-F03 rather than as a comment gap.

## Limitations

- Inline `#[cfg(test)]` modules and `src/build_system/tests/**` were not audited for comments.
- User-facing message text inside `InfrastructureFailure` strings (for example `source_loading.rs:407`) is diagnostic wording, not code commentary, and was not assessed.
- Retained dependency-path and clause shapes may change under the syntax migration. No finding depends on syntax-shape handling.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: each cited comment and the code it describes in `source_tree_index.rs`, `source_discovery.rs`, `discovery_missing_source_load.rs`, `source_package_discovery.rs`, `source_loading.rs`, `discovery_traversal.rs`, `source_discovery_error.rs` and `create_project_modules/mod.rs`, plus closed AUD-0002-F05 for overlap.
- Result: 7 confirmed, 0 corrected, 0 rejected. All seven remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.

## Resolution 2026-12-03

F01–F07 are closed. The source comments cover entry-only ownership, the
synthetic loader and its indexed result order, later SourceId assignment,
the Stage 0 module map, the single synthetic walk, resolver ownership and
the four discovery failure outcomes. The narrow Rayon selector and
finalization ordering were already accurate. The structural traversal
finding AUD-0043-F02 stays open. Independent source and Rust QA reviewed
the new wording. Exact noncomment comparison and scoped formatting passed.
