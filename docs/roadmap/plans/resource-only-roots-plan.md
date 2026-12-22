# Resource-only roots implementation plan

**Goal** Share selected files with nearby modules through a comment-only `@resources.moth`. A site can display and offer a deliberately invalid Moth example for download without compiling it or exposing private source.

**Architecture** Stage 0 assigns physical ownership before source discovery. It authorises file requests using the existing support-package visibility rule. The compiler and builder consume the same resolved file values, resource origins and output plans they already use for module-owned files.

**Spec** The contract below extends ownership in `docs/docs/resources/file-paths.mtf` and `docs/docs/resources/file-values.mtf`. Those pages own selector syntax, results, collection rules and evaluation costs. Promote the marker rules to the permanent references during implementation.

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | Explicit file selection, direct collections and static site planning | Verify prerequisites in Phase 0 |

## Accepted contract

### Assign the directory before interpreting its files

An exact, case-sensitive regular file called `@resources.moth` marks its containing directory. Accept whitespace and ordinary single-line `--` comments only. Structured documentation and TODO comments are not marker content, since the marker creates no semantic source unit. `-- [` remains ordinary comment text. Validate the marker even when nobody uses the directory. Reject every other token. A marker cannot be executed, imported, selected directly or downloaded. The marker creates no semantic module, declarations, compiler job, entry, page, package assembly or provider registration.

The directory name supplies the scoped root. There is no special `@resources` import. A consumer can write `@examples/hello.moth` for `site/examples/hello.moth` when `site/examples/@resources.moth` exists. A marker at the selected build root affects ownership but publishes no name. Selecting a different build root establishes its own boundary. Neither `@/` nor a checked site link grants file access. Keep rejecting `@/examples/hello.moth`, absolute paths and parent traversal.

| How the file is reached | Eligible files | Access |
|---|---|---|
| Owning semantic module, with or without a marker | Existing local assets and content | Ordinary file rules. Local `.md` and `.mtf` retain explicit `Content` where supported. Semantic `.moth` stays inaccessible as a value. |
| Exclusively resource-owned directory | Ordinary files including `.moth`, `.mtf` and `.md` examples | Raw access only |
| Scoped resource name beside any of `@mod.moth`, `@entry.moth`, `@package.moth` or reserved `@config.moth` | Ordinary assets only. Protect all three source extensions, even from metadata lookup. | Raw access only |

Raw access permits a tracked URL, metadata, strict UTF-8 and bytes through the established selectors. Reject `Content` even within a mixed request. Raw examples need no renderer. They contribute no helpers, semantic sources, orphan checks, nested references or prelude names. Config remains build-only and cannot read files.

Apply the table to exact paths and direct collections before opening a target or enumerating a directory. An external `@examples/*.mtf::File()` against a paired root fails even without matches. In a purely raw directory `@examples/*.moth::File(Utf8)` skips the marker and can return an empty collection. All reserved markers, config files and their canonical targets are inaccessible. Diagnose unknown or malformed special names during structural discovery. Reject aliases that disguise a forbidden target or cross an ownership boundary.

### Authorise the consumer once per use

- Use the same scope as a structural support package. Its nearest ancestor with `@mod.moth` or `@entry.moth` and eligible normal sibling branches and their descendants may consume the root. For a support consumer require its own nearest normal owner to be a strict descendant of the resource owner's normal ancestor. Exclude same-scope support siblings, the marked directory's own private subtree, ancestors above the owner and unrelated branches. Shared helpers must satisfy every consuming role.
- Ordinary subdirectories remain within the owner. A nested semantic root, support package or independent resource marker stops traversal. Resolve a nested root only through its own eligible name. Preserve lexical and canonical checks for hidden `_` directories, exact package libraries, registered source trees, outputs and other excluded paths.
- Keep package compilation boundaries closed. A facade may export a selected value under ordinary public-value rules. Its consumer gains no filesystem access. Retain synthetic scope in direct-file and standalone template modes. Respect encountered boundaries without searching above the selected root or constructing a project namespace.
- Only semantic and resource surfaces of the same directory may share the root claim. A file expression selects file access. Dependency clauses, qualified occurrences, re-exports and registered provider requests retain their own rules. A marker alone can satisfy none of them. Reject overlapping distinct visible claims, including case-only matches. Preserve disjoint scopes, existing ambiguous-facade handling and legal private directories. A failed lookup ends at its selected owner.

## Acceptance scenario

Create a homepage at `site/@entry.moth` and a blog at `site/blog/@entry.moth`. In `site/examples/` put a marker, `picture.png`, a valid UTF-8 but syntactically broken `hello.moth` and `views/card.mtf` with a broken qualified reference. Use the following in the blog entry.

```moth
@builder/web/site Route

samples #= @examples/*.moth::File(Utf8)
posts #= @posts/*.mtf::File(Content)

[loop samples |example|:
    [if example.utf8 is |source|:
        [: [example.metadata.path] [source.length()]]
    ]
]

[$in routes, loop posts |post|:
    [if post.content is |body|:
        [Route::Page(path = post.metadata.stem, body = body)]
    ]
]
```

Keep `blog/posts/` unmarked. Use this expression in both `blog/posts/first.mtf` and the homepage.

```moth
[$html:<img src="[@examples/picture.png]" alt="Picture">]
```

Under the default trailing-slash policy expect `./examples/picture.png` on the homepage and `../../examples/picture.png` in `blog/first/index.html`. Verify one identical image, the example path `hello.moth` and its character count on the blog index. No original source or marker is copied. Add a live download link to `@examples/hello.moth` and expect exactly one extra file at `examples/hello.moth` with the original bytes.

## Delivery rules

Follow `AGENTS.md` for language, style, testing and validation. Track the checkboxes in order. Read the affected compiler, build and data-layout authorities. Inspect existing owners before editing. Use native paths for IO and portable logical names for metadata. Keep display text out of identity. Use a hard cutover. Delete superseded checks and fixtures with their callers. Add no migration diagnostics, compatibility paths, parallel parsers, registries or scans.

Start each task with a failing assertion in its primary test owner. Run it again after implementation. At every phase boundary independently review correctness, privacy, diagnostics, stage ownership, duplication, Rust style and assertion strength. Preserve typed source diagnostics with authored spans, related sites and frozen context. Keep operational failures in ordered infrastructure errors. Reserve `compiler_bug!` for proven internal impossibilities.

Record exact commands, selections, results and blockers in working notes. Require non-empty test selections. Fix findings and rerun affected checks before proceeding. Commit only coherent passing slices. Keep changes together if separating them would expose private files. Update support evidence with verified behaviour. These reviews confer no formal audit coverage.

## Phase 0. Verify the activation tree

- [ ] Mark the existing roadmap bullet active in place. Check both progress matrices against working examples of explicit content, raw values, direct collections, const publication and generated pages. Confirm public export collisions and exact package isolation. Resolve prerequisite gaps at their owner before integrating dependent work.
- [ ] Trace one request from `src/compiler_frontend/paths/file_references.rs` through `src/build_system/create_project_modules/`, the compiler value resolver, resource publication and HTML placement. Locate directory and synthetic resolution, check-only preparation and dev watches. Use `index.md` to find moved owners. Identify any early extension rejection to replace.
- [ ] Run `cargo test -p moth create_project_modules_file_reference`, `cargo test -p moth resource_inputs` and `cargo run --quiet -- tests --case html_resource_relative_basic --terse`. Select scoped visibility and export controls from `cargo run --quiet -- tests --list`. Record the baseline and confirm the owner map.

## Phase 1. Index the marker and partition ownership

- [ ] In `src/build_system/tests/create_project_modules_source_tree_index_tests.rs` cover empty markers, CRLF comments, ordinary bracket-led comment text separated from `--` by whitespace, rejected structured comments, invalid UTF-8, braces, directives, templates, wrong case, unknown special names, non-regular files and escaping or aliased markers. Check typed reasons and locations. A marker alone adds zero jobs and entries.
- [ ] In `source_tree_index.rs` recognise the marker before generic invalid-root rejection. Reuse sorted traversal, regular-file and root-alias checks, the source loader and lexer. Establish directory ownership from the current entries before `source_stem_from_file_name` can reserve a helper name. Avoid a second tree walk. Continue structural validation beneath raw roots.
- [ ] Exclude raw candidates before provider and helper claims, owned sets and orphan detection. Trace `module_inventory.rs` and `source_discovery.rs` for downstream assumptions. Preserve paired semantic membership. Test a raw sample beside a same-stem directory, then add a semantic root and expect ordinary helper checks. Exercise each root role, multiple roles together, config protection, nested boundaries and the selected build root. Verify entryless check and HTML build policy.
- [ ] Name focused tests with `resource_root`. Run `cargo test -p moth resource_root`, existing discovery controls, `cargo check -p moth` and `just fmt-check`.

## Phase 2. Resolve scoped claims

- [ ] In `project_module_graph.rs` separate the consumer-position check in `support_is_visible_for_role` from the support-facade precondition. Keep that precondition for declaration lookups. Supply the actual nearest normal ancestor and exclude the marked subtree even when the marker lacks a `ModuleId`. Reuse role checks in `module_inventory.rs`. Never manufacture a module or semantic edge.
- [ ] In `module_namespace/mod.rs` and `module_namespace/route_publication.rs` check the scoped claim alongside existing collisions. Extend `create_project_modules_structure_collision_tests.rs` for competing markers, helper and facade claims, aliases, concrete public routes, package prefixes and reserved `core` or `builder` names. Assert both locations in stable order. Cover legal co-location, disjoint scopes and an unmarked `core/` asset directory. Keep the existing registered source-path exclusion.
- [ ] Test the visibility contract by role including an entry-only parent, paired helper and nested support consumer. Repeat within a source-package boundary and deny traversal across exact external builds, even under a visible alias. Reject declaration access through a marker alone and fallback to a different local folder. Reverse privileged and denied lookups to catch cached grants. Cover nested content and check-only requests.
- [ ] Run `cargo test -p moth resource_root` and the selected namespace, export and package controls. Compare graph jobs and public surfaces with the unmarked control.

## Phase 3. Resolve files under the authorised owner

- [ ] In `file_reference_resolution.rs` use the retained request and scope to classify eligibility before physical lookup. Replace any unconditional early `.moth` rejection while preserving `MothFileHasNoValue` without probing ordinary source. Check permission before reusing a cached target. Validate case, containment, canonical ownership and actual file kind per member. Apply boundary checks in `SingleFileReferenceResolver` too. Reject a marker as direct input. Test an explicit document, a missing nested lookup and a marked child directory. Preserve the existing owner-relative resolver for unmarked local files.
- [ ] Extend `create_project_modules_file_reference_tests.rs` for every table row. Exercise denied empty collections, marker-only matches, hidden paths, nested owners, disguised source aliases and escaping symlinks. Test an invalid UTF-8 binary through metadata, bytes and a failing mixed UTF-8 selection. Assert no partial result. Request `@examples/views/card.mtf::Utf8` and verify `views/card.mtf` as the logical path with no nested lookup. Move the card to ordinary ownership and request `Content`. Expect its bad reference to fail.
- [ ] In `src/compiler_frontend/paths/resource_identity.rs` preserve paired assets' module origins. For a pure owner use stable package identity plus boundary-relative directory and an owner-relative `PortableResourcePath`. Extend `StableResourceOwnerId` only if needed. Update exhaustive encoding, remapping, placement and diagnostic consumers. Exclude aliases, consumers, absolute paths, rendered URLs and hashes from origin identity.
- [ ] Reuse `module_resources.rs`, `resource_inputs.rs` and folded-value publication. Equal origins must agree on canonical byte sources. Preserve occurrence spans even when requests share bytes. Publish associations only on success. Run `cargo test -p moth resource_root`, `cargo test -p moth resource_identity` and direct-template, collection and package identity controls.

## Phase 4. Verify output and rebuilds

- [ ] Extend a primary case or register `resource_root_shared_files` in `tests/cases/manifest.toml` for the acceptance scenario. Assert rendered text, exact copies and absences. Add focused rejection cases for marker content, paired source exposure, private traversal and raw conversion. Check diagnostic family, reason and use sites.
- [ ] Trace `src/build_system/resource_unions.rs`, `src/projects/html_project/resource_output_plan.rs` and `src/build_system/output/`. Reuse reachability, package prefix encoding, URL contexts and managed cleanup. Retain project-relative placement and injective exact package prefixes across re-export and aliasing. Distinguish provider-generated origins. Verify a paired asset used locally and through the scoped name produces one copy. Exercise entry metadata, standalone CSS, configured origins and mixed browser bases. Give a paired entry a generated file matching a live asset, even with equal bytes. Expect both sites in a conflict before emission. Cover file/directory and portable case collisions.
- [ ] Extend `resource_inputs_tests.rs`, `resource_union_tests.rs` and the dev harness under `src/projects/dev_server/`. Use `src/compiler_tests/` for cross-build assertions beyond the runner. Compare each successful edit with a clean build. Check input dependencies directly where dev recompiles. Avoid adding caches to prove reuse.

| Edit | Expected result |
|---|---|
| Change only bytes behind a URL or metadata request | No semantic byte dependency. Refresh live copies only. No emission read or hash for unused URLs. |
| Change selected text or bytes | Refresh dependent semantic values. A live download retains the original bytes. |
| Add, rename or remove a match | Refresh ordered membership. Ignore unrelated edits. Remove obsolete managed outputs after success. |
| Remove a directory, recreate it empty and add a match | Distinguish missing, empty and populated results. Recover under both notify and polling without restart. Remove and restore a required file too. |
| Add, invalidate or remove a marker or semantic root | Recompute ownership and privileges. Verify diagnostics, recovery watches and unchanged last successful output on failure. |
| Drop successive consumers | Keep one copy until the last live use disappears. Preserve unmanaged files. |

- [ ] Run the registered cases with `cargo run --quiet -- tests --case <case-id> --terse`, focused Rust tests, HTML-JS, supported static HTML-Wasm and affected feature lanes. Verify non-emitting checks enforce scope without writing. Exercise target-specific placement in builds. Compare reversed creation order and debug/release semantics. Run `just validate`.

## Phase 5. Preserve the contract and retire the plan

- [ ] In `docs/docs/resources/{file-paths,file-values}.mtf` add the access table, marker exclusions and raw example beside a compiled article. Replace unconditional source-kind restrictions. Keep selector definitions in one place. Align Basic examples, navigation and cheatsheet where affected.
- [ ] Under `docs/docs/` update `project-structure/{module-roots,project-layout}.mtf` and `packages/{project-local-packages,module-visibility,dependency-paths}.mtf` for ownership, visibility, collisions and package isolation. Preserve the three semantic roles and the separate build-only config.
- [ ] Update `docs/build-system-design.md` for source sets, topology, physical resolution, resource placement and invalidation. Update `docs/compiler-design-overview.md` for retained references, Stage 4 and stable origins. Revise the data-layout authority where stored facts change.
- [ ] In `docs/docs/progress/@entry.moth` update file paths and discovery. Add a resource-only roots row only if needed to distinguish scope. In `docs/docs/progress/packages-and-builders/@entry.moth` update project-local packages, source file kinds and HTML/dev coverage. Record actual cases, tested targets, rejections and unsupported lanes. Keep proposals out of both matrices. Require passing privacy cases before narrowing any blanket restriction.
- [ ] In `docs/roadmap/roadmap.md` remove stale deferrals for delivered direct collections and explicit reads. Preserve existing deferrals for encodings, recursive searches and runtime work once. Keep global folders, alias and filter configuration, automatic copying, transforms, raw source execution, reflection and package traversal outside this contract. Add no speculative tasks or placeholders.
- [ ] Update `index.md` for moved or fundamentally changed owners. Mark materially affected rows in `docs/roadmap/audit-log.md` stale. Record unrelated concrete issues in `docs/bug-reports.md`. Delete this file and its roadmap bullet together in the completion commit. Clear the completed prerequisite from Core Math fast counterparts and preserve its position.

## Final Slice review

- [ ] Independently trace an authorised example, a denied paired request and a compiled article through the final diff. Review diagnostics, role checks, semantic membership, origin sharing, emission and recovery. Remove redundant paths, state and fixtures. Seek independent correctness and style review where available. Resolve findings before completion.
- [ ] Run `moth check docs --terse` and `moth build docs --release` with the current compiler or documented Cargo equivalents. Inspect generated changes, links, tables and examples. Never edit generated pages manually. Rerun affected gates after fixes. Require passing `just validate-full` on the final integrated tree before merge into main. Report exact results, platform limits and unrun gates.
