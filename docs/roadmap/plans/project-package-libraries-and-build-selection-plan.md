# Project package libraries and exact build selection implementation plan

> **For agentic workers:** Use the repository's current planning, testing and Slice review rules. Implement tasks in small checked slices. This is a compiler and build-system plan, independent of Lappet runtime implementation.

**Status:** Phase 0 design decisions recorded. Implementation remains queued. Complete this compiler work before Lappet package work or native readiness milestones resume.

**Goal:** Resolve explicitly declared, exactly versioned Moth-source packages from configured project-local dependency libraries. Use one compiler-owned configuration and dependency path model and compile each package in an isolated graph.

**Architecture:** The config compiler retains package declarations without binding or evaluating their targets. Bootstrap applies fixed project settings to determine library roots. The build system resolves exact package build identities from those roots before Stage 0 constructs dependency graphs. The frontend owns path/qualifier syntax and canonical semantic identities. File-local source clauses only bind already selected packages.

**Specification:** The current compiler and build-system design authorities, `docs/docs/packages/dependency-paths.mtf`, `docs/docs/project-structure/project-config.mtf` and the retained ObVer reference at `docs/docs/packages/obver.mtf`. The accepted V1 rules below supersede the unconditional ban on config dependency declarations only for the exact form described here. They introduce `project.package_libraries`, not the legacy `package_folders` setting. Transfer these rules into the permanent authorities before retiring the plan.

## Status and prerequisites

- Current slice: docs-only Phase 0 decision checkpoint. Config preparation on this base rejects dependency clauses, the closed project schema omits `package_libraries` and bootstrap does not resolve authored external package builds.
- Baseline: this base has namespaced public export implementation and fixtures. The prior export results and the `a515` xtask's ObVer parser pin (`8a7a575df153e5b3253175f69a5e5cdf6960ed07`) record provenance only. They do not qualify compiler integration or install a parser dependency on this tree.
- Next action: start Phase 1 retained grammar. Phase 3 first consumes both Phase 1's declarations and Phase 2's validated roots. The phase order schedules work, not independent landings or a dependency between Phases 1 and 2. Land coupled changes with a working resolver when an earlier landing would leave unused state, accept unresolved declarations or change source ownership prematurely.

Prerequisites are existing single-source config compilation, retained path/header syntax, canonical package graphs, immutable public interfaces, separately compiled source package boundaries, valid `@package.moth` facades and stable package identity/fingerprints. Do not add a second parser or package graph representation to satisfy this feature.

## Accepted V1 contract

### Syntax and identity

A top-level dependency clause in `@config.moth` declares a direct external package and its exact ObVer build:

```moth
@cool_package::2026.32.5
@renderer::2027.2-debug as graphics

project #= (
    name = "game",
)
```

- Every config dependency clause is an external Moth-source package declaration, never a file-local import or dependency of config evaluation. Only one whole-package name and optional replacement root alias are permitted. No selected symbols or module subpaths are accepted in config V1.
- `::` conceptually qualifies a dependency *provider* with a selected build identity. V1 supports only the complete exact ObVer identifier for external packages in config. It is not a general expression operator, a public route segment or an arbitrary compile-time settings override.
- The V1 package's canonical external name is one valid project/package identifier, matching one physical package-directory component. The source path `@cool_package/forms` may name a public namespace route within the selected facade, not a different installed package. Namespaced registered third-party package identities require separate directory/identity design.
- A version qualifier is required. Unqualified external package declarations are diagnosed, rather than selecting the latest installed build or a default. Relative and absolute filesystem paths are not source-level dependency declarations.
- A project-local root alias replaces the source-visible canonical import root for that project. It does not create a second name, change the canonical package or build identity or change output resource prefixes. Repeated declarations of one canonical name, even with different versions or aliases, fail within one compilation boundary.
- Ordinary project source imports `@cool_package` or `@cool_package/forms` without an ObVer qualifier. For the alias above, source imports `@graphics`. No `::` qualifier is accepted in ordinary source dependency clauses, qualified expressions or file values in V1.
- Canonical package/build identity includes the exact ObVer build, including its optional label. File-local aliases and physical paths remain provenance, not semantic identity. Distinct build identities may coexist privately across separately compiled dependency graphs when their owners select them.

The existing `Choice::Variant` expression grammar stays unchanged. Header preparation recognises the version-qualified config-dependency form in its own syntactic position. The path tokenizer currently terminates at `:`. Change that one owned path/header grammar deliberately and retain a typed build qualifier rather than reparsing a string later. Do not introduce a generic selector registry, a new token language for arbitrary settings or speculative source-module variants.

A future extension may permit a module with an explicitly defined variant set to be selected by `@module::selector`. It requires an independent contract for producing variants, build/config inputs, interface identity, graph and cache compatibility and consumer visibility. This plan neither implements such a producer nor allows imports to recompile existing modules.

### Dependency library layout

A **package library** is a directory containing package directories. A **package directory** is named exactly after the canonical package name and contains version directories. A **package version directory** is named after one canonical ObVer build identifier and is the compilation root of that build.

```text
game/
    @config.moth
    @entry.moth
    packages/                   # default package library
        cool_package/           # package directory
            2026.32.5/         # exact installed build
                @config.moth
                @package.moth
            2026.32.5-debug/
                @config.moth
                @package.moth
        renderer/
            2027.2-debug/
                @config.moth
                @package.moth
```

- `<project root>/packages` is the sole default library. The CLI neither creates nor consults a global directory. An absent default folder is allowed when no selected package requires it.
- `project.package_libraries` takes an ordinary folded collection of Strings naming project-root-relative directories. The field is fixed-only: it cannot depend on `$config` inputs, even through helper constants. Bootstrap consumes it as build-control metadata and never publishes it through `@project`.
- An explicit collection replaces the default. An explicitly empty collection disables external package lookup. Diagnose each exact dependency at its authored declaration without probing any candidate paths or falling back to `packages` or any other location.
- V1 library paths must remain within the selected project root after lexical and canonical containment checks. Reject `..`, absolute paths, symlink escapes, overlapping library roots, a library identical to the selected project root and overlap with owned output locations using typed diagnostics. A valid library remains a subdirectory of the project but is excluded from its ordinary source index. A future managed global library can be an explicitly configured source only after its separate trust, ownership and installation policy is approved.
- Every validated library subtree is excluded from the consuming project's ordinary source index regardless of its name. The same lexical and canonical exclusion facts govern check-only units, helper/import lookup, physical file-reference admission and ordinary dev watch dispatch. Retain the independent underscore-prefixed exclusion rule. Index a selected version directory only in its own package compilation.
- The selected build requires `@package.moth` at its root and matching `project.name` and canonical `project.version` from its own `@config.moth`. For a selected external package these identity fields are fixed-only and cannot depend on `$config` inputs. Validate ObVer only for external dependency build identity. An ordinary application keeps its existing configurable optional `String` version and can omit it or use a value that is not ObVer. Do not treat the folder name alone as authority for package identity.
- `@core/*`, `@builder/*` and the synthetic `@project` root retain their reserved provenance. An authored package cannot claim those roots.

### ObVer exact selection

Use the [ObVer specification](https://nyejames.com/pages/obver), not SemVer precedence or an ad hoc split on dots.

- Format: `YYYY[-MM[-DD]].MINOR[.MICRO][-LABEL]`. Require a nonzero four-digit year, valid Gregorian month and day where supplied and lowercase ASCII `snake_case` labels. `MINOR` and `MICRO` each take one to six decimal digits (`0` through `999999`) without leading zeroes, except for `0` itself.
- `MICRO=0` is omitted canonically. `2026.32.0` may be accepted in a request and normalised to `2026.32` for lookup. Installed directory names and package metadata use canonical spelling.
- The full canonical identifier, including any label, is the exact build identity. `2027.2` does not select `2027.2-debug` or vice versa. Labels have no ordering relative to the unlabelled build or to each other.
- Numeric precedence compares parsed year, month, day, minor and micro, with absent numeric components treated as zero. The V1 resolver uses exact identity, not precedence, ranges, latest-version selection or compatibility guessing.
- Preserve ObVer's release and immutability rules in its independent canonical reference. Version solving, automatic updates, lockfiles and managed integrity checks are later work. Do not infer build compatibility from matching numeric precedence.

### Resolution and compilation

- Bootstrap retains authored config dependency declarations from the existing frontend preparation path, folds only permitted config constants and applies fixed library roots. Config never binds imported symbols, evaluates dependent package code or gains a config dependency graph.
- Resolve each *declared exact build* by constructing `library/package_name/canonical_version` under each configured library root. Inspect only these candidates. Do not scan unrelated installed packages or walk the whole filesystem.
- If two libraries contain the same requested canonical name and exact build, report an ambiguity with both locations. Different installed versions in different libraries do not conflict unless the declaration could select both. No implicit local-first precedence or fallback exists.
- Report a missing exact build at its authored declaration. If the ordinary source index already exists and knows a same-named local module, add a hint that config declares external packages only. Do not scan for the hint, require it before indexing or use it when lookup is disabled. A local module never participates in package resolution.
- Use the same fixed set of library roots for the entire dependency closure. Each dependency compiles separately with its own config, private project globals, source index and public facade, and may declare its own exact dependencies. A nested dependency config cannot change the invoking project's search-root environment. Reject an authored attempt to set package libraries within a dependency rather than silently ignoring it.
- Source clauses can bind only the project's declared direct roots and the explicitly allowed Core/Builder/project-local providers. Transitive external package dependencies are private to their declaring package. Registered public virtual export routes remain views of their owning facade, not new packages.
- Resolver output is one immutable canonical package/build catalogue consumed by Stage 0 and the existing public-interface, link and compatibility owners. Programmatic compiler/builder clients and the CLI supply the same resolved facts. No manager download, lockfile, duplicate registry or automatic package discovery path is introduced.
- Distinguish user configuration/name/version errors, missing package filesystem/IO failures, invalid package structure and incompatible cached artefacts through the existing diagnostic/operational failure lanes. Include the authored config span and candidate paths where applicable.
- Deterministic graph order does not depend on directory enumeration or search-root order. Preserve authored order for diagnostics and canonical identities for package outputs and resource prefixes.

## Explicit exclusions

No global library creation, out-of-project library roots, arbitrary absolute or relative source imports, download/update commands, version ranges, dependency solving, lockfile format, native build scripts, WIT imports or automatic runtime package admission. No general configurable build variants for local modules and no import-time configuration overrides. Do not merge this work with Lappet's native ABI, Core conformance or security assessment.

## Implementation phases

### Phase 0: Baseline and exact contract checkpoint

- [x] Review the repository rules and the compiler, build, package, config and path authorities for this checkpoint.
- [x] Inspect the config service, retained dependency grammar, Stage 0 index, source package registration, builder SDK and collision/diagnostic owners. Assign the planned handoffs to their existing owners.
- [x] Accept `project.package_libraries` as a fixed-only folded collection of Strings. Record omission, explicit replacement and the declaration-site diagnostic when exact dependencies have no libraries to search.
- [x] Ratify the build qualifier spelling `@name::ObVer`, V1 one-component external names and the deferral of source-level and local-module selectors.
- [x] Verify the retained ObVer reference against the upstream specification. The docs release build and standalone rendered grammar, counter bounds, canonical `.0`, exact label example and upstream link passed.
- [x] Run focused baselines on this tree: `namespaced_public_exports`, `namespaced_public_exports_private_path_bypass_rejected`, `config_project_local_dependency_rejected`, `project_globals_optional_input_values` and `project_globals_default_optional_fields` passed. These runs do not qualify downstream native package support.

### Phase 1: Retained config declarations and typed exact build identity

- [ ] Cover qualified declarations, labels, aliases, invalid dates/counters/labels, duplicate canonical dependencies and forbidden local/selected-symbol imports. Preserve the existing optional and configurable application `project.version` behaviour, including non-ObVer Strings.
- [ ] Extend the existing retained dependency-path syntax in the compiler. Parse a typed exact build qualifier only for top-level config declarations, preserving original source spans and Choice expression grammar.
- [ ] Reuse and pin the official upstream ObVer parser at its first live compiler use. Qualify compiler integration on this tree then. Use its typed exact build identity for the qualifier and for external package identity validation. Do not add a second parser or version model, reparse retained declarations in the resolver or apply ObVer validation to ordinary application metadata.
- [ ] Keep config constant folding free of provider interfaces. Return retained dependency declarations as separate build-owned inputs. Run focused frontend/config tests and the codebase Slice review.
- [ ] Keep authored exact declarations rejected until the resolver consumes them and resolves each request or diagnoses a real failure. Land the coupled changes with the first working resolver consumer if necessary. No dormant parser or retained state and no placeholder diagnostic.

### Phase 2: Library configuration, containment and source exclusion

- [ ] Add the fixed-only field and sole default local `packages` library. Validate an explicit collection once at bootstrap before Stage 0 indexes project source. This work does not consume declarations. Land it with Phase 3 if it would otherwise retain unused roots or exclude ordinary source under `packages` before an authored dependency can select a build.
- [ ] Reject path traversal, external symlinks, duplicate/overlapping roots, overlaps with source/output ownership and source-dependent settings with precise typed diagnostics.
- [ ] Use the same validated lexical and canonical root facts in canonical/check-only/source-provider discovery, the existing file-reference admission and watch-interest owners and both dev-server dispatch paths (notify and polling). For missing targets, apply exclusion using the lexical path and the canonical ancestor facts already available.
- [ ] Cover the default and custom names, explicit empty roots, no global auto-creation, an absent unused default and underscored folders. Test direct and symlinked file references, including missing targets, and exclusion from change dispatch through both notify and polling. Run focused indexing/build tests and Slice review.

### Phase 3: Exact catalogue lookup and independent graphs

- [ ] Consume Phase 1's retained declarations and Phase 2's validated roots. Resolve only authored exact package/build identities from those roots, with no precedence. With an explicitly empty collection, diagnose each exact declaration without probing or falling back, even if the default library contains a matching build. Validate a selected facade plus matching declared name/version. Reject missing, malformed, duplicate and escaping candidates.
- [ ] Extend the existing source-package registration, graph/publication and resource identity owners. Use the canonical package name and full exact build identity to distinguish versions and labels in graphs, public origins and resource/output prefixes. Keep source-visible names and aliases as boundary-local bindings, not identity keys. Use one immutable catalogue and the canonical graph service, not another registry or graph. Compile each selected version directory in its own package boundary, not as an application child module. Preserve private dependency configuration and canonical IDs across boundaries.
- [ ] Test root alias replacement, reserved roots, local-name hints only when an ordinary index is available, duplicate aliases, direct-only visibility, transitive packages and distinct identities and resource outputs for different transitive versions and labels.
- [ ] Test selected source public routes through the existing virtual namespaced exports. No duplicate registration for public nested paths. Check that a dependency cannot override library roots or drive package identity with config inputs.
- [ ] Verify deterministic ordering when the configured library order changes. Verify byte-identical contents in two matching locations still cause ambiguity. Run graph and integration tests and Slice review.

### Phase 4: Integration, documentation and final gates

- [ ] Reconcile `docs/build-system-design.md` bootstrap, source indexing, package declaration/resolver and fixed bootstrap order with this accepted contract. Document the narrow exact-declaration exception to the config dependency-clause ban. Keep rejecting the legacy `package_folders` setting.
- [ ] Update `docs/compiler-design-overview.md` path preparation/config handoff, the canonical package path and config references and the language cheatsheet. Keep config non-semantic and avoid a second compiler parser. Align the package manager's consumption contract without implementing it.
- [ ] Add focused CLI, builder SDK, library collision, exact ObVer identity/label, invalid config and graph-determinism integration cases, including source outputs and package-only builds.
- [ ] Check documentation links, stable capability/ABI fingerprints, invariant and output-resource policy, regression tests and relevant feature lanes. Run the repository documentation gate and the final `just validate-full` gate with the proper toolchain.
- [ ] Perform the repository Slice review, reconcile outstanding incidental findings and retire this plan in its completion commit while removing the roadmap entry.

## Review focus

1. **One parser and graph:** Do config clauses remain retained frontend syntax, with no config binding and no parallel Stage 0 path parser?
2. **Isolation:** Can an installed package leak into ordinary project discovery, be imported transitively without declaration or inspect the consumer's `@project` data?
3. **Exact identities:** Can two ObVer labels, distinct package versions or source aliases accidentally share an artefact identity or resource-output prefix?
4. **Containment:** Can lexical paths, symlinks, malformed metadata or duplicate libraries redirect resolution outside the project or silently choose the wrong package?
5. **Future-proof syntax:** Is `::` limited to a real V1 package-build selector without creating a generic module configuration engine or perturbing Choice construction?

After this plan is implemented and the permanent compiler/build authorities are updated, Lappet can resume its separately gated native readiness and package milestones. The Lappet runtime and host ABI remain unchanged by this plan.
