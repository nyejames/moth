# Compile-time file selection and generated routes implementation plan

**Goal** One `@entry.moth` can publish a blog index, a page per post and a feed. The compiler supplies finite typed values. The HTML builder owns addresses, validation and static output. Every page works on a direct request with JavaScript disabled.

| Status | Current slice | Blockers | Next action |
|---|---|---|---|
| Queued | None | Coordinated syntax, Custom Type values, bracket receivers and post-cutover const preparation | Verify capabilities in Phase 0 |

**Sequence** Preserve the delivered exact package selection contract. Establish file selection and output planning in ordinary modules before extending visibility to scoped resource roots. The roadmap preserves the position of constrained closures. Routing itself needs no callback, runtime filesystem, Wasm aggregate lowering or request-time router.

**Worker instructions** Follow `AGENTS.md` and the routed authorities. Track the checkboxes in order. Use the current owners on the activation tree if files have moved. Promote the contract below to its permanent references with each implementing slice. This is an Alpha hard cutover. Remove the replaced paths and migrate all consumers together. No alias for old syntax, transitional API, fallback, migration diagnostic or staged deprecation.

## Acceptance example

Use `blog/@entry.moth` with two ordinary articles at `blog/posts/hello-world.mtf` and `blog/posts/second.mtf`. Give them distinct headings. The blog module owns `posts/`. A resource-only marker there would make the articles raw.

```moth
@builder/web/site Route

posts #= @posts/*.mtf::File(Content)

[$in title:Blog]
[$md:# My blog]

[$html, loop posts |post|:
    <a href="[@::(post.metadata.stem)]">[post.metadata.stem]</a>
]

[$in routes, loop posts |post|:
    [if post.content is |article|:
        [Route::Page(
            path = post.metadata.stem,
            title = post.metadata.stem,
            body = article
        )]
    ]
]

[$in routes:
    [Route::File(path = "feed.xml", content = "<feed/>")]
]
```

With default URL settings the index links to `/blog/hello-world/` and `/blog/second/`. Expect `blog/index.html`, `blog/hello-world/index.html`, `blog/second/index.html` and the exact seven bytes `<feed/>` in `blog/feed.xml`. Neither original article is a download. The controlled stems are HTML-safe. Escape arbitrary link labels before interpolating them in `$html`.

Any finite constant input works. With `years #= [2024, 2025]` and `render_archive #{year I32 -> String: return [:Archive [year]]}` the following contribution creates two archive pages. The `path` field supplies the target of `cast`.

```moth
[$in routes, loop years |year|:
    [Route::Page(
        path = cast year,
        title = [:Archive for [year]],
        body = render_archive(year)
    )]
]
```

## V1 contract

### Select by grammar and position

A slash descends the current hierarchy. An attached `::` selects within its domain. A final `*.ext` changes only cardinality. Decide the domain before physical lookup. Never probe alternatives or infer a different meaning from the expected type.

| Form | Meaning |
|---|---|
| `@renderer::2027.2-debug as graphics` | One exact ObVer build in a top-level `@config.moth` dependency. Bootstrap stays independent. |
| `@graphics/forms`, `@helper symbol` | Existing facade route or qualified declaration. Keep the same-line rule, provider visibility and `$export` routing. |
| `@vendor/drawing.js as drawing` | Registered provider clause. In expression position `@vendor/drawing.js` is an ordinary file. |
| `@posts/hello.mtf::Content` | A final explicit extension selects a file in source expressions. Preserve ordinary path quoting and strict case. |
| `@blog::hello`, `@blog::feed.xml` | The extensionless family selects a generated output. Dots on the right belong to its key. |
| `@/` | Existing structural site root. No filesystem edge. Bare `@/blog` and `@/logo.svg` stay invalid in code. |
| `Route::Page(...)` | Normal variant construction, including `::Page(...)` with a known receiver. |

Ordinary imports use the configured root or alias without a version.

Ordinary file resolution starts at the declaring module root, including nested helpers and templates. Retain source-package isolation, canonical containment and reserved, hidden and library exclusions. No file reads from config, absolute host paths, `@./`, parent components, descent across nested owners or paths assembled from strings. The observing page changes URL rendering only.

### Choose the value and the work

| Selection | Type for one file | Type for a collection | Required work |
|---|---|---|---|
| Bare | `String` | `[String]` | Track the original resource. Only a reachable URL requires publication. |
| `::Content` | `String` | `[String]` | Prepare and fold supported content. |
| `::Utf8` | `String` | `[String]` | Strictly decode original UTF-8. |
| `::Bytes` | `[Byte]` | `[[Byte]]` | Preserve every byte and its order. |
| `::File()` | `File` | `[File]` | Return metadata without a payload read. |
| `::File(Content, Utf8, Bytes, Url)` | `File` | `[File]` | Return metadata and only the selected subset. |

The predefined type has the following shape. This is explanatory syntax.

```moth
File = (
    metadata = (
        name String,
        stem String,
        extension String,
        path String,
    ),
    url String? = none,
    content String? = none,
    utf8 String? = none,
    bytes [Byte]? = none,
)
```

- Protect exactly `File` like `Error` in compiler bindings, including aliases. Keep `file`, `_file`, field labels, `Route::File` and MON labels legal. Use one nominal identity with a declaration-owned anonymous metadata type. A function taking `File` can accept any selection. It must check optional fields normally. Ordinary construction, projection, mutation, option capture and publication apply. User data cannot mint an origin or open a file.
- For `@posts/hello.en.mtf` metadata is `"hello.en.mtf"`, `"hello.en"`, `"mtf"` and `"posts/hello.en.mtf"` in field order. Split the last extension once. Keep the owner's logical spelling with forward slashes. Exclude aliases from other consumers, host paths, installation paths, URLs, permissions and times.
- Require parentheses for `File(...)` and distinct literal arguments in any order. Accept ordinary comma layout and a trailing comma. Each selected field is present even for empty data. Unrequested fields are `none`. A failed read or conversion fails the whole request. No bare `::File`, direct `::Url`, selector chain, `::stem`, `::All`, expressions in selector arguments or implicit loading on access.
- `Utf8` strictly decodes the original bytes and preserves U+FEFF and line endings. `Bytes` preserves nominal `Byte` values including zero and 255. Neither selection parses source. `Content` accepts `.mtf` under every builder and `.md` only when its adapter is enabled. Reject other extensions, including for an empty collection. Require matching logical and canonical content kinds. Preserve the implicit const `$md` body, fixed Core HTML/CSS prelude, nested templates, qualified dependencies and isolated scope of `.mtf`. Plain Markdown retains its renderer, raw HTML and literal links.
- Bare eligible `.mtf` and `.md` paths are deliberate download URLs, even without a Markdown adapter. Only reachable URL pieces publish original bytes. A rendered article can keep its images live independently. Metadata and URL selection alone require no payload read during compilation.
- Ordinary semantic `.moth`, protected markers and other owners' private files stay inaccessible through every view and alias. A selected package can read its own eligible files. An exported constant conveys a value without granting path access. Direct document APIs keep their explicit root rendering.
- Remove extensionless content providers, qualified content lookup and implicit content re-exports. Keep one internal synthetic constant per selected canonical content source, distinguished by full extension. Permit `intro.md`, `intro.mtf` and `intro.moth` together. Preserve genuine helper-versus-folder collisions and ordinary declarations named `content`.

### Enumerate direct children

Accept a single unquoted wildcard stem and one literal extension after an explicit parent directory. `@posts/*.mtf` includes `hello.en.mtf`. Reject `@*.mtf`, `*.en.mtf`, `**`, partial stars, wildcard parents and alternatives. Quoted stars are data subject to the ordinary path rules. Use ordinary Moth to order, filter and combine collections, for example `all_posts #[File] = [..articles, ..notes]`.

Enumerate immediate eligible regular files in ascending bytewise UTF-8 order of their portable owner-relative names. Match the final extension case-sensitively. Skip directories, hidden subtrees and compiler markers. An eligible `_draft.mtf` differs from a hidden `_drafts/` directory. Retain distinct authorised logical names even when they share a physical source. Diagnose unsafe aliases and ambiguous spellings. Never drop a bad match.

An existing permitted directory with zero matches gives a typed empty collection. Validate owner and requested kinds even then. A missing parent, non-directory or missing exact file fails and retains a recovery interest. One match still gives a sequence. No zip, flattening or implicit record wrapper.

### Contribute static outputs

Export one nominal type from `packages/builder/web/site/@package.moth` alongside `root` and `url`.

```moth
$export
Route = (
    path String,
:
    Page = (body String, title String? = none),
    File = (content String),
)
```

The HTML builder registers `routes` as a const receiver of `[Route]`. Resolve the official exported identity. Source still imports names explicitly. No implicit prelude expansion or structural lookalikes. The compiler composes the declared type. Only the builder interprets its variants.

- Only direct top-level `$in routes` in a selected directory entry contributes. Stored or nested inserts retain ordinary semantics. Helpers can return values. Imported entries stay dormant. Reject `$runtime` on named inserts and route contributions in synthetic single-file mode. Facades publish no pages.
- Apply normal typed body rules. `[one_route]` contributes an element and `[many_routes]` contributes a compatible sequence. Head spread uses `..`. Ignore layout whitespace. Reject literal text or incompatible formatters. Concatenate in source and iteration order. Empty results add nothing. Other root destinations keep their text contracts.
- Keep one directory page per actual entry, even with only route contributions. Compile the entry once and run its start at most once on its own page. Children inherit global document settings only. No inherited slots, body, startup, JS, Wasm, synthetic entry or per-child compilation.
- Each `path` must be one concrete, non-empty portable child component. Use the same component validation for definitions, literal links and computed keys. Reject unresolved anchors, absolute paths, separators, dot segments, controls, query/fragment delimiters, percent escapes, device names and invalid portable spellings. Never trim, slugify, lowercase or suffix a key to repair it.
- `Route::Page(path = "x", ...)` claims `x/index.html` under the entry. Dotted keys remain pages. Render the HTML body once. Escape titles, preserve prefix/postfix and distinguish empty from missing. `Route::File(path = "feed.xml", ...)` requires an extension and writes the final string as UTF-8 at that exact name without decoration or extra newline. Reserve `index.html` for page identity.

### Link to a generated output

| Expression | Site lookup |
|---|---|
| `@::hello-world` | Current declaring module's entry family. A post at `blog/posts/a.mtf` refers to the blog's children. |
| `@blog::hello-world` | Family below the declaring module's logical directory. At project root this selects the blog. |
| `@/blog::hello-world`, `@/v1.0::intro` | Explicit site-root family. Use for dotted family names. |
| `@/::key` | Root entry's family from anywhere in the site. |
| `@::(post.metadata.stem)` | One constant `String` key. The same parentheses work after any explicit family. |

Bind relative families where authored, independent of helper subdirectories, re-exports and rendering depth. Require a logical project module for a relative family. Package code may carry an explicit site-root selection to its consumer. Accept digits, hyphens and dots in literal keys. Use a parenthesised expression for keys requiring quoting. Dynamic file names, build versions and representation names remain invalid.

A checked link is a structural `String`. It creates no entry, physical input, import or ordering edge to its destination. Validate live links after collecting all selected outputs, including forward and mutual references. Match the exact family and key, including case. An authored child alone cannot satisfy a generated key. Keep normal syntax and type checking for inactive branches without demanding their targets. Ordinary `@/`, `site.root`, unchecked `site.url` and handwritten URLs retain their meanings.

In `$md` and implicit `.mtf` accept static `@::hello-world (Read)`, `@blog::hello-world (Read)` and `@/blog::hello-world (Read)`. A plain target never evaluates Moth. Use a nested expression in `$html` for computed links. Plain `.md` links and images stay literal.

## Delivery rules

- Start each phase with a read-only trace of the current owners. Add failing controls, implement the smallest coherent change, verify positive output and specific failures, then review ownership, style, deletion and coverage. Commit a passing slice. Keep Phase 1 atomic. Use `tmp/` for evidence. Record command, revision, profile, selected count and limitations. Zero matches provide no evidence.
- Use `cargo test -p moth --lib FILTER` for Rust filters and `cargo run --quiet -- tests --case ID --terse` for integration cases. Register new user-facing contracts in `tests/cases/manifest.toml` with `tests/cases/<id>/input/` and `expect.toml`. Extend an existing primary case where possible. Use local Rust tests for invariants and `src/compiler_tests/` for actual multi-build or multi-module checks the runner cannot express.
- Preserve source spans, deterministic diagnostics and configured capacity, template, memory and work limits. Keep authored errors as retained facts until the proper diagnostic owner. Preserve primary syntax errors. Use typed infrastructure failures for operational faults and `compiler_bug!` only for proven impossibilities. No AST, TIR, handles or donor-local indexes cross a completed handoff. Use native paths for IO, stable identities for comparison and the existing portable display and diagnostic helpers for reporting.
- Run `cargo check -p moth`, focused tests, affected feature lanes and `just fmt-check` for Rust work. Apply the documentation checklist alongside each slice. Follow the current testing and validation guides when owners or commands move.

## Phase 0. Verify the activation tree

- [ ] Activate the existing roadmap bullet in place. Read the style guide, cheatsheet, developer language index, affected unsuffixed references, both progress matrices and the architecture owners in Phase 6. Verify exact external package selection, namespaced exports, typed bracket composition, nominal and anonymous construction, option capture and profile-independent const publication. Hold at a missing prerequisite. Never introduce a parallel grammar.
- [ ] Trace a provider clause, qualified content access, bare file, downloadable asset, config qualifier and named root insert. Inventory uses in packages, docs, scaffolds, examples, SDK, tests, generated input strings and benchmark fixtures. Start with `git grep -n -E '@[^[:space:]]+[[:space:]]+content|\.(mtf|md)([^[:alnum:]_]|$)' -- '*.moth' '*.mtf' '*.rs' '*.toml'`. Inspect quoted paths, aliases, namespace bindings and public routes separately.
- [ ] Run `file_value_content_dependency_pair`, `file_value_resource_dependency_pair`, `html_builder_root_slot_resource_liveness`, `html_resource_origin_prefixed` and current config build tests. Save visible docs content, links and release output inventory. A missed bare-content conversion still type checks as `String` and can silently publish a source document.

## Phase 1. Replace implicit content providers in one cutover

Paths below are relative to `src/compiler_frontend/` or `src/build_system/create_project_modules/` unless qualified. Implement one path from retained request to ordered members to ordinary values. Exact files use a one-element range from day one.

### 1.1. Retain one request

- [ ] Add `file_selection_syntax` controls for each table row, reordered lists, quoted non-ASCII names, precise spans and a following template colon. Fail on whitespace around `::`, duplicates with both sites, missing parentheses, unknown names, chains and executable selector arguments. Keep comments, raw listings, multiplication, ordinary variants and qualified declarations unchanged.
- [ ] Extend `paths/const_paths/{mod,components}.rs`, `paths/path_syntax.rs` and `tokenizer/lexer.rs`. Generalise the attached separator at `scan_build_qualifier`. Keep the sparse `PathSyntaxId` side data, compact `PathSyntax`, item spans, remapping, freeze and limits. Keep ObVer parsing in bootstrap, including zero micro normalisation, labels, exact installed builds, duplicate detection, replacement aliases and excluded libraries. Preserve highlighter and token recovery boundaries.
- [ ] In `headers/file_parser.rs` and `paths/file_references.rs` separate nonphysical outcomes from a file request. Record cardinality, direct versus record shape and a closed representation set. An empty record request is valid. Preserve per-item sites separately from the normalised set so a duplicate can label both occurrences. Replace the exclusive content-or-resource classification. Neither a suffix nor an expected type determines which payloads to prepare. Keep the cheap `SourceKindNoFileValue` outcome for semantic `.moth` until scoped access can distinguish a raw owner.

### 1.2. Delete superseded lookup

- [ ] In `source_tree_index.rs` narrow `source_stem_from_file_name`, `ordinary_helper_source_stem` and `single_file_namespace_inventory` to declaration candidates where they form claims. Keep full content inventory and canonical ownership. In `module_namespace/mod.rs` update `populate_same_module_entries` and `resolve_entry`. Remove redundant `SameModuleSource.source_kind` and unsupported-kind checks once all helper claims are Moth source.
- [ ] Replace the recognised-kind loop in `paths/path_normalization.rs::candidate_dependency_files_for_source_kinds` with the eligible `.moth` candidates. Preserve direct and parent fallback, explicit-suffix diagnostics and protected config names. Remove `DependencyCandidateSupport` and redundant registry plumbing from this lane. Keep adapter support in `src/builder_surface/source_file_kind_registry.rs`. In `paths/path_resolution.rs::resolve_dependency_to_source_file` verify the canonical declaration kind so a `helper.moth` alias of `actual.mtf` cannot restore old lookup.
- [ ] Convert `moth_template_ambiguous_source_same_stem`, `moth_template_ambiguous_folder_same_stem` and `html_markdown_collision_with_moth_template` into coexistence controls. Assert distinct results, an ordinary helper exporting `content` and genuine folder conflicts. With only a content file, old clauses and qualified reads fail by ordinary missing-provider rules. Explicit file suffixes never bind content as a declaration.

### 1.3. Resolve and order authorised inputs

- [ ] Extend `FileReferenceResolver` and `SingleFileReferenceResolver` in `file_reference_resolution.rs`. Keep scope-specific admission local. Preserve canonical and synthetic boundaries. Share post-admission canonical kind and request checks. Test `safe.txt` pointing to protected `private.moth` across all views and `alias.mtf` pointing to `real.md` for content. Reject before registration. Preserve an allowed same-kind alias.
- [ ] Keep one `ResolvedFileReferenceTable` row per `(SourceId, PathSyntaxId)`. Replace the exclusive success target with a checked range in shared member storage. Each member gives the logical name and only requested facts for content source and validated kind, raw input and URL source. Preserve distinct nonphysical and diagnosed outcomes. Update `class_accepts_outcome`, bounds validation and remapping. An empty successful range never means unresolved.
- [ ] In `resource_inputs.rs` reuse canonical registration, existing read storage and transactional associations. For semantic reads retain one immutable snapshot shared with `source_loading.rs`, `source_preparation.rs` and `discovery_owned_source.rs::prepare_owned_source_input`. Keep selected data alive in the prepared input. `prepare_check_only_module` can drop its temporary registry and a binary input has no `SourceDatabase` text slot. Do not retain registry borrows, put arbitrary bytes in `SelectedSourceTextMap` or copy buffers per occurrence. Share the same snapshot with a live download. Never combine values from different versions.
- [ ] Feed only demanded content to the existing preparation worklist. `discovery_traversal.rs::walk_reachable_sources` and `src/projects/html_project/moth_template/bundle.rs::collect_content_candidate` should consume the validated member kind directly. Remove repeated extension classification. Keep `template_content_identity` for supplied snapshots. Invoke `plain_markdown.rs` only for selected Markdown and the existing template frontend for selected Moth templates.
- [ ] Gate `headers/ordering_hints.rs::content_source_targets` on a requested content view, including inside `File(...)`. In `module_dependencies.rs` build `ContentSourceTargets` from member ranges. Resolve one `content_constant_path` per source. Expand each occurrence before the existing `sorted_dependency_edges_for_header` deduplication and ordering. Preserve member evidence and the missing-source diagnostic. Stage 0 closes provider dependencies. Stage 3 orders local declarations.

### 1.4. Fold, publish and migrate

- [ ] Register `File` once through the predefined type machinery and `headers/binding_environment/visible_names.rs`. In `ast/file_value_resolution.rs::resolve_file_value` use ordinary nominal, option and collection construction. Keep exact scalar identity via `ast/const_values/store.rs`. Check length and budget before allocating per-byte nodes. Test limit failure and rollback. Test exact-name protection, `file` as a value, `Route::File` and MON labels. No file handles, lazy getters or backend-specific file representation.
- [ ] In `ast/module_ast/scope_context.rs` and `ast/generic_functions/materialisation/frozen_file_references.rs` replace content/resource-only capture with the ordinary `folded_value.rs` publication path where values are complete. Share projection and reconstruction across live and frozen views. Preserve stable origins, declaration ownership, repeated allocation identity and use spans. Test imported constants, re-exports, helper generics in another module, uninstantiated bodies, member projection, byte indexing and option capture.
- [ ] Add `file_selection_representations`. For `guide.md` containing `# Hello\n` assert rendered `<h1>Hello</h1>\n`, original text, exact bytes and correct option presence. Test metadata alone, each individual view, reordered mixtures and all four together. Test empty values, BOM, CRLF, multibyte text, invalid UTF-8 and binary zero and 255. A malformed template selected as metadata, URL, bytes or UTF-8 must introduce no content edge or parse error. The same file selected as content fails.
- [ ] Cover canonical, orphan-only, single-file and package paths in `module_inventory.rs`. Test orphan-only byte access after discovery, inactive references, nested cycles, failed reads and a content-plus-download snapshot followed by a disk edit. Check-only jobs never enter outputs. In `single_source_compilation/moth_template.rs` and the direct service, preserve bounded sibling access, supplied-bundle identity and diagnostics. Unrooted documents and display names grant no host access.
- [ ] Migrate the Phase 0 inventory. In `docs/docs/resources/@entry.moth` move `@file-values content as file_values` to `file_values #= @file-values.mtf::Content` after dependencies. Use `[..file_values]` for direct text emission or `[file_values]` in a text body. Put `$export` above explicit constants for facade publication. Remove obsolete binding payloads, re-export branches, stale diagnostics and duplicate tests.
- [ ] Adapt `file_value_content_dependency_pair`, `moth_template_facade_reexport_content`, `html_markdown_facade_reexport` and `qe_mixed_format_cycle_rejected`. Retain `file_value_moth_rejected` and `config_file_value_path_rejected`. Run the `file_value`, `file_reference` and `moth_template` Rust filters, `cargo test -p moth-lexical`, affected SDK tests and docs gates. Diff the baseline inventory and article HTML. Block on any unintended raw download. Run `just validate` before the integration commit.

## Phase 2. Expand direct collections

- [ ] In `paths/const_paths/components.rs` recognise the final pattern. Resolve the parent with the existing permission checks. `source_tree_index.rs` can collapse aliases and omit ordinary assets. Obtain one sorted logical listing per authorised parent per build where needed. Filter by suffix and pass matches through Phase 1 admission. Share listings across views without sharing permissions across consumers. No package-wide scan or per-selector cache.
- [ ] Feed the same member ranges through the worklist, ordering and folded values. Preserve typed empties and charge the ordinary collection budgets. Record membership separately from payload reads. A metadata-only file edit cannot change the value. A rename can.
- [ ] In `resource_inputs.rs` and `src/projects/dev_server/watch.rs` retain the selected parent or nearest recovery ancestor even after a failed build. The polling path in `collect_directory_fingerprints` records files only. Include presence of selected directories so missing to empty to missing is observable. Exercise both notify and polling, add, rename, remove, non-match and hidden output changes. Avoid watching unrelated trees.
- [ ] Add `file_selection_collections` with reverse-created `b.mtf`, `a.mtf`, `x.md` and `deeper/c.mtf`. Assert ordered names and bodies, the result types above and one or zero matches. Test `*.txt` hiding a protected source alias. Test two logical names for one canonical template yielding two records and one preparation. Reject invalid patterns, forbidden or unsupported empty selections, missing parents and an unsafe final member. Repeat with reversed creation order and worker counts.
- [ ] Add `file_selection_last_member_cycle`. The last member reaches the selecting constant through a qualified helper. Require the real cycle sites. The UTF-8 selection creates no such edge. Test a late nested provider, overlapping exact and collection reads, an unused branch and a generic body. Run `file_selection` and the affected discovery, service and ordering cases. Check that expansions do not rescan the directory or search a growing member list per use.

## Phase 3. Plan and emit static outputs

### 3.1. Register one typed receiver

- [ ] At review, trace where a second builder would supply another exported nominal sequence and read its ordered occurrences. Keep route interpretation and URL policy in HTML. Deliver only `[Route]` here. Public SDK registration and reads follow separately.

- [ ] Add `html_generated_route_values` using the years example, an empty loop, a prebuilt sequence and repeated inserts interleaved with ordinary fragments. Test a renamed import, re-export and helper result. Reject text, incompatible payloads, a same-shaped local type, runtime work, invalid root use and an unregistered builder destination.
- [ ] Export `Route` from `packages/builder/web/site/@package.moth`. Change `src/compiler_frontend/builder_root_slots.rs::BuilderRootSlotSchema` from a name set to one ordered mapping of names to receivers. Keep text as the default. Register the sequence by package and exported type identity in `src/projects/html_project/html_project_builder.rs::frontend_surface`. Use the normal package graph to prepare the receiver before type checking a retained typed insert. Hook the existing retained root-insert fact into preparation, with no second scan. Do not inject a source binding, load the package for unrelated entries or add plugin callbacks.
- [ ] In `src/compiler_frontend/ast/templates/top_level_templates.rs` supply that receiver before bracket composition. Follow `collect_const_top_level_fragments`, `FoldedConstTemplateResult` and `AstConstTopLevelFragment` to publication. Preserve the text fast path. Keep ordinary user slots and `$slot` definitions out of builder dispatch. Carry aggregates via the existing owned `PublicFoldedValue` graph, stable nominal identity and insert and element evidence. Never stringify a record or lower a static contribution to runtime HIR.
- [ ] In `src/build_system/resource_unions.rs` factor the structural string visit from `append_public_folded_value` for reuse in `append_const_fragment_resources`. Traverse present options and active payloads. The union can ignore a repeated allocation reference after visiting its definition. A per-output observation cannot. Resolve shared allocations using existing graph identity, with bounded traversal. Preserve fragment and element ordinal, origin and span. A projected-away URL creates no copy. A shared image used by two children creates two observations and one copy.

### 3.2. Share planning between check and build

- [ ] Start with a generated `archive` and a later authored `blog/archive/@entry.moth`. Reverse discovery order. Require both source sites in stable order and an unchanged prior manifest and output tree. Test two elements from one loop with the same key and distinct member or iteration evidence.
- [ ] In `src/projects/check.rs::execute_check_messages_with_warning_owner` use `src/build_system/build.rs::ProjectCompilation::from_frontend` once for successful canonical application results requiring site planning. It already validates facades and assembles entries. Replace the separate `validate_frontend_facade_boundaries` call on that path. Retain its guard for diagnosed or blocked results and the lighter proof where there is no site to plan. Preserve the source database, warning owner, discovery stops and failures. Keep transient check-only jobs outside the plan. Preserve entryless checks and existing non-HTML behaviour.
- [ ] Split planning from the render loop in `HtmlProjectBuilder::build_backend`. Reuse one ordered output list for both commands. Interpret the official typed values once in the HTML owner. Derive each authored route once via `output_plan.rs::CanonicalPageRoute` and `derive_logical_html_path`. Derive each child from its parent route. Store the parent index and refer to the existing payload. Never fabricate entry paths or clone module graphs.
- [ ] In `resource_output_plan.rs::HtmlResourceOutputPlan` reserve every known destination and attach observations to the output that uses them. `plan_entry` currently assigns the whole union to the parent. Separate shared source placement from per-output URL context. Extend `reserve_identity` to retain the actual producer instead of silently coalescing builder claims. Retire the later native-path `output_path_owners` comparison. Reuse `src/build_system/output/output_path.rs::OutputPathIdentity` and component prefixes. The exact lookup and portable collision checks can index the same output records.
- [ ] Freeze common claims. Phase 4 validates live links against this table before rendering. `check` stops before lowering, emission reads, filesystem destination probes and writes. Build also reserves selected provider outputs, runtime glue and companions through existing target planners including `plan_wasm_output_from_route`. Reserve known namespaces before lowering and check any late concrete names before publication reads or writes. Reuse `planned_runtime_module_output_paths`. Keep the existing `resource_destination_collision_preflights_before_read` guarantee. Test a `page.wasm` conflict that only applies to a selected Wasm build. Never invent a backend selection for `check`.

| Claim | Required result |
|---|---|
| Same entry and exact key, including page versus file | Reject even for identical content. |
| Page at `x` | Claim `/x`, `/x/` and `/x/index.html` under its parent, including redirects. A file claims its exact address. Reject overlaps across authored pages, children and assets under every URL policy. |
| Same portable destination or encoded address, case collision or file occupying a required directory | Reject. Allow unrelated descendants of a page directory. Test invalid keys including `.`, `..`, `a/b`, `a\b`, `%2f`, `a?q`, `a#q`, `CON` and a trailing dot. |
| Live resource, provider, shared glue or JS/Wasm companion | Reject conflicting producers. Preserve only proven sharing such as the same origin at the same path or existing identical glue. |
| Writer and dev reservations | Protect `.moth_manifest`, `__moth/events`, `__moth/ping`, `__moth/runtime-report` and required directory prefixes in both profiles. |

### 3.3. Emit through current owners

- [ ] Keep ordinary `html_slot_plan.rs` text processing intact. For a child page give `document_shell.rs::render_html_document_shell` its own route, fresh title/defaults, rendered body, empty script and no import map. Test absent and empty titles, markup escaping, core CSS, parent metadata isolation and one parent start.
- [ ] For a generated file use `OutputFile::new` and `FileKind::Bytes(rendered.into_bytes())`. `src/build_system/output/writer.rs` already manages this independent of suffix. Keep containment, symlink, manifest and regular-file replacement policy. Test stale feed removal, an unsafe target and preservation of an unrelated unmanaged neighbour. No cleanup extension list.
- [ ] Select the `html_builder_root_slot_` cases from the manifest for interleaving, unknown targets, imported-root isolation, runtime rejection and resource liveness plus `html_builder_slot_stylesheets_dedup`. Run the preflight test above and `check_accepts_a_directory_with_only_an_api_facade`. Put focused coverage in the existing HTML, command and writer test modules.

## Phase 4. Resolve checked links and browser URLs

### 4.1. Preserve link identity

- [ ] Add `html_generated_links` with two mutually linked posts, a feed link inside a helper and an absolute site family used in another module. Test hyphens, digits, dotted families, Unicode and spaces via computed keys. A literal string containing `"@blog::missing"` stays text.
- [ ] In the retained path owner parse the literal key or hand a parenthesised key to the ordinary expression parser. Preserve its own dependency edges. Reject runtime, non-String and unresolved-character keys. Extend the existing structural string representation alongside Text, Resource and SiteRoot. Carry the stable family, key and occurrence through const storage, templates, public values, generics and reachable HIR. Include family and key in semantic fingerprints. Keep the rendered URL and origin policy in the physical output key. Composition works. Character observation before rendering fails, including length, comparison and map-key use.
- [ ] In `src/compiler_frontend/ast/templates/styles/markdown/{parsing,inline,output}.rs` recognise the complete checked target before `target_prefix_length` treats `blog:` as a scheme or `/` as a site link. Emit the same structural piece via `push_link`. Test missing keys, malformed reserved targets, labels, section IDs, code and opaque children. Preserve `@blog (Blog)` as prose and ordinary `@/blog`, `@./`, `@../`, `@#id`, `@?q`, `@//` and scheme links, including `::` later in a URL. Leave `plain_markdown.rs` independent.
- [ ] Resolve the live occurrences from Phase 3, including reachable runtime alternatives. Report missing site, family, key, authored-only target and case mismatch at the link span. A direct template service can preserve the structural result but cannot invent a site for extraction. No search through rendered characters.

### 4.2. Use the observing document's browser base

- [ ] Share page spelling between `src/projects/routing.rs` and the dev redirect owner. Navigation uses the target kind and configured origin once. Emit the directory form for `trailing_slash` and `ignore` and the slashless form for `no_trailing_slash`. Preserve file suffixes. Encode UTF-8 segments once and escape for the surrounding format once.
- [ ] In `src/projects/html_project/structural_url_renderer.rs` share the observing context across `render_owned`, `render_resource_origin` and `lowering_map`, including the reachable link map. Derive relative paths from the effective browser base. When one non-root document can be served from two bases, use an origin-prefixed site path for its document-relative assets. No single relative path works in general at both depths. This narrowly changes the current relative-only rule for authored and generated documents. Do not inject `<base>` or rewrite authored URLs.
- [ ] Use that calculation for metadata, stylesheets, runtime strings, inline imports and import maps in `external_js/runtime_glue/{mod,import_map}.rs`, the script in `wasm/artifacts.rs` and fetch in `wasm/js_bootstrap.rs`. Remove hardcoded document-relative `./page.js` and `./page.wasm` assumptions. Keep `build_package_asset_path_map` module-relative, standalone CSS relative to its stylesheet and generated files relative to their own directory.
- [ ] Resolve real requests against each address below with origin `/site` and again at the default origin. Reuse one folded article at two depths. Test runtime companion requests as well as markup.

| Address and policy | Reference to `assets/a.svg` |
|---|---|
| `/site/blog/hello/` with directory canonicalisation | `../../assets/a.svg` |
| `/site/blog/hello` with redirected index | `../assets/a.svg` |
| Both slash forms under `ignore` or slashless plus a directly served index | `/site/assets/a.svg` |
| `/site/blog/feed.xml` | `../assets/a.svg` |

### 4.3. Serve the successful generation

- [ ] In `src/projects/dev_server/static_files.rs` keep `resolve_request_with_file_exists` decoding and precedence for index aliases, exact files and directory pages. Test all URL styles with `redirect_index_html` on and off, queries, origin mounting, malformed encodings and file versus page resolution. Map XML feeds to `application/xml`. Preserve other MIME rules.
- [ ] Separate the real homepage from the launch fallback `homepage_rel.or(first_route_rel)`. In `server.rs` use the mounted canonical URL of the first normalised authored page if there is no homepage. A successful blog-only build launches the blog and returns 404 for `/`. Use `NotFound` for this case. The existing `MissingEntryPage` response returns 200. Keep failed-build diagnostics and synthetic single-file behaviour. Run `directory_build_without_homepage_launches_the_first_route`.
- [ ] In `build_loop.rs` and `http.rs` publish output kinds with the validated served snapshot. Intersect `validated_html_entries` with authored entries for runtime reports. Generated pages get development reload only. Generated files get neither injection nor runtime reporting, even with an HTML MIME type. Preserve generation handshake and failed-build recovery. Use existing snapshot keys without another filesystem scan. Test that unmanaged HTML does not become a reportable entry.
- [ ] Run the `structural_url_renderer`, `routing`, `static_files`, `http`, `runtime_report`, `build_loop` and `watch` Rust filters and new link cases. Verify production files separately from served responses.

## Phase 5. Prove the integrated cutover

- [ ] Register `html_generated_static_blog` from the acceptance example. Add an image used only in an article, a sibling entry and checked links in both directions. Assert exact paths, titles, rendered content, downloads and absent raw sources. Children need no runtime companions. Verify HTML-JS and static HTML-Wasm, debug and release. Test an ordinary parent with startup separately.
- [ ] Build repeatedly in one temporary output tree. Compare each success with a clean build of the same inputs, including managed outputs and manifest ownership. After failure inspect both sites where applicable, the previous successful tree and recovery. Run non-emitting checks separately. Verify semantic dependencies directly when the dev worker rebuilds from scratch. Never infer cache reuse from an unchanged output or introduce an incremental engine.

| Mutation | Required evidence |
|---|---|
| Empty collection, add, edit, rename, then remove the last post | Keep the index. Add or update only intended content. A stale live link fails. Fix it and verify old pages disappear. |
| Break the final template or introduce a cycle, then repair it | Identify the member, publish no partial site and recover without restart. |
| Add `Url` to `File(Content)`, then use and drop the URL | Only a live use publishes the original. Drop the last image use and feed contribution. Remove managed files and preserve unmanaged neighbours. |
| Change URL-only bytes, then selected bytes | Refresh a live copy without semantic byte dependence. The explicit read changes the folded value. |
| Introduce an authored conflict, then change origin or URL style after repair | Check and build agree on common failures. Replan links and companions with stable keys and resource ownership. |

- [ ] Compare one many-post build with an unchanged project using existing counters. Check one listing per authorised parent, one semantic preparation per selected canonical source and one compilation per authored module. Inspect hot loops for repeated path conversion, allocations and per-child lowering. Avoid timing assertions. Run `just validate`.

## Phase 6. Permanent references, matrix and retirement

Apply these edits with the owning implementation phases. The planning PR queues work and records deferred design only. Use the final phase to reconcile the complete tree.

### Documentation owners

- [ ] Under `docs/docs/` make `resources/file-paths.mtf` own dispatch, scope and enumeration and `resources/file-values.mtf` own the result table, metadata, strict decoding, cost and publication. Update `language-overview/{comments-and-naming,strings-and-characters}.mtf`, `packages/{dependency-paths,dependency-clauses,public-reexports,module-visibility}.mtf` and code examples for exact reservation, config selection and explicit exported constants.
- [ ] Update `moth-templates/{moth-template-files,content-dependencies,template-scope,moth-template-limits,implicit-markdown}.mtf` and `markdown/{markdown-files,markdown-dependencies,rendering-contract,choosing-a-content-format}.mtf`. Remove implicit provider examples. Distinguish explicit rendering, raw views, plain links and the direct service.
- [ ] Update `project-structure/{entry-config,entry-runtime-and-fragments,html-routing-and-artifacts,project-config}.mtf` and `packages/builder/site/site.mtf` with the blog, checked versus unchecked navigation, URL bases, output claims and launch policy. Reconcile `templates/{template-slots,template-control-flow,markdown-formatting}.mtf`, `template-directives/slots.mtf` and `constants/const-templates.mtf` for typed inserts. Align Basic pages, entries, navigation, cheatsheet and sample inputs. Link to each owning rule instead of duplicating it.
- [ ] In `docs/compiler-design-overview.md` revise adapter demand, ordering, folded values, structural strings and typed entry publication. In `docs/compiler-data-layout-design.md` cover sparse selector spans, member ranges and snapshot lifetimes. Update `docs/moth-surface-syntax-design.md` and section 14 of `docs/unified-bracket-construction-design.md` for dispatch, explicit content and the registered sequence receiver.
- [ ] In `docs/build-system-design.md` reconcile source sets, check-only boundaries, semantic reads versus publication, ownership, invalidation, site preflight, manifest cleanup and dev publication. Replace blanket relative-only and single-output assertions. Retain explicit per-artefact rendering.

### Support evidence and roadmap

- [ ] In `docs/docs/progress/@entry.moth` update Paths and dependency clauses, Qualified expression references and File paths in value position. Remove extensionless content support. Replace the all-String claim. Add a direct collections row for order, empty matches, cycles and watches. Narrow Resource and filesystem extensions by removing the eligible source-text deferral. Retain runtime IO, first-class paths, extensionless resources and transforms. Update template, style and entry rows for checked links and const receivers.
- [ ] In `docs/docs/progress/packages-and-builders/@entry.moth` update Moth template and Plain Markdown content assets, source file kinds, HTML project builds, builder root slots, entry policy and Static site URL package. Add a static generated routes row for page/file outputs, collisions, dev behaviour and tested JS/Wasm lanes. Distinguish common checks from build-only failures. Retain `site.url` as unchecked and preserve unrelated partial package status.
- [ ] Record actual passing cases, negative coverage and target limitations. Keep scoped resource visibility queued. Avoid speculative support rows. In `docs/roadmap/roadmap.md` remove the queued wording for `routes` under Builder slot and template constraints on delivery. Keep arbitrary typed outputs, runtime inserts, stylesheet grouping and head deduplication deferred.
- [ ] Keep File selection and static route follow-ups as the single location for UTF-16 policy, richer searches, binary generated payloads and request-time or client-side routing. Remove stale deferrals of shipped work. Leave custom codecs, contextual constants, MON loading and arbitrary path construction outside V1. Record concrete new follow-ups with the missing decision and owner. An unfulfilled V1 case blocks retirement.
- [ ] Update `index.md` for moved or fundamentally changed owners. Mark materially affected audit rows stale and log unrelated concrete findings in `docs/bug-reports.md`. Delete this file and its roadmap bullet in the completion commit. Keep resource-only roots queued against the delivered capabilities.

## Final Slice review

- [ ] Independently trace a raw read, an explicit download, the last matched article, a shared image, a mutual link and a conflict through the complete diff. Perform the manual architecture checks in `docs/developer-docs/style-guide/validation.mtf`. Verify stable identity, budgets, diagnostics, ownership, no duplicate processing and no compatibility code. Fix findings and rerun affected checks.
- [ ] Run `cargo run --quiet -p moth-cli --bin moth -- check docs --terse` and `cargo run --quiet -p moth-cli --bin moth -- build docs --release`. Inspect changed routes, examples, anchors, tables and accidental downloads. Never edit `docs/_release/` by hand. Require affected feature lanes and passing `just validate-full` evidence on the final integrated tree before merge into main. Report exact scope, results and unavailable checks.
