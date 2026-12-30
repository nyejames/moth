# Moth Build System Design

The build system selects commands/capabilities, bootstraps configuration, discovers source, constructs project/package graphs, schedules compiler services, plans linked artefacts and owns output writing.

Official execution is limited to Lappet-hosted native Wasm and browser JavaScript/HTML5 with integrated Wasm where useful. A full-stack builder composes these two environments. Check, LSP and other compiler tools are overlays, not additional execution backends. The SDK can compose supported capabilities, packages and outputs, but it is not an open runtime or compiler-backend plugin system.

`docs/compiler-design-overview.md` owns semantic identities, compiler stages, artefact contents, generated semantics, fingerprint domains and validation. Its authority rules and companion references apply here. This document owns orchestration and build policy, not another definition of compiler facts.

The project-structure references define configuration directives. `docs/docs/directives/directives.mtf` defines directive grammar and extension limits. This document defines the build system's responsibilities for applying and validating those contracts.

## Task-reading guide

Read the opening authority text and `Architectural invariants` in both documents for every build-system task. Heading paths use `>` for nesting. Read a selected section through the next heading of the same or higher level, including children unless narrowed explicitly. Read both documents fully for cross-boundary changes or thorough reviews.

| Task | Read here | Compiler companion |
|---|---|---|
| Commands, capabilities and tooling | `Selected command and capability surface` and `Command and tooling policies` | New semantic capability or validation-root owners |
| Config, inputs, project globals, root fragments and builder slots | Relevant `Project bootstrap` subsection | Stage 4 constants/directives and config service |
| Discovery, ownership and source preparation | `Source indexing and source sets` and `Prepared-source orchestration` | Module input and Stage 1-3 contracts |
| Modules, packages, facades and namespaces | Relevant `Project and package topology` subsection | Stable identities and public interfaces |
| Compile waves, publication and failures | `Deterministic scheduling and graph outcomes` | Module outcomes and diagnostics/identity |
| Generated source functions and scalar binding instances | `Generated-function boundary` and `Mixed-target planning and validation` | `Generated concrete functions` and `Trusted scalar-parametric bindings` |
| Entries, packages, reachability and validation roots | `Entry and package link planning` | Link facts and target validation |
| HTML assembly, partitioning, variants and runtime | Relevant `HTML project builder` subsection | Backend handoff and routed memory contracts |
| Resources, URL contexts and conflicts | `Resource linking and output placement` | Stage 4 file values/resources |
| Output roots, manifests and transformations | `Output ownership` | Selected builder/lowerer handoff |
| Development reuse and persistence | `Incremental and persistent artefacts` | Fingerprint domains |
| MON tooling and static assets | `MON tooling and static assets` | `Rust-only MON service` |

Use `index.md` and owning module entry points for code locations. Source-path inventories are navigation, not design contracts.

## Architectural invariants

- One command selects one artefact builder and any tooling overlays before config validation. Source config does not select physical targets or builders.
- `@config.moth` is one self-contained compile-time source. It can declare exact external source builds for bootstrap to resolve, but config evaluation never loads a provider or binds its symbols.
- Stage 0 owns source ownership, canonical project/package graphs, legal topology and deterministic scheduling. Each physical module compiles once per boundary.
- Compiler-owned preparation retains syntax for graph construction and later binding. Build code neither parses a competing grammar nor assembles semantic stages.
- Published modules, interfaces and generated sidecars are immutable. Diagnosed modules expose no partial interface. Builders receive success-only linkable inputs.
- Compiler expression stores end at their owning semantic handoff. Build aggregation consumes owned values and validated artefacts with their required identity contexts, never AST expression IDs or live parser/TIR authority.
- Entry activation, package assembly and target partitioning consume compiled facts without deferred source compilation.
- Moth-source packages remain Moth-linked when emitted as Wasm. WIT supplies foreign bindings, not native semantic interfaces.
- Binding-backed code is classified independently by compiler-authorised trust provenance and per-callable constraint facts. Custom builder registration cannot attest that user foreign code is safe.
- Trusted scalar registration is compiler-owned. Builders consume concrete call targets and select validated physical implementations. They do not define limits, infer types or reinterpret the source signature from a target mapping.
- Physical file references establish conservative graph/input membership before executable selection. Exact output liveness does not change that membership.
- Compiler-owned resource origins/uses are distinct from build-owned byte sources, placement and URL contexts. Builders never rediscover resources by scanning rendered strings.
- Ordinary `$config` and static `if` do not change source graphs, declarations, exports or package topology. Structural `$feature` selection has a separate pre-graph contract.
- Numeric type identity and defaults are language-owned and fixed at `I32`/`F64` for unconstrained whole/binary-float literals. Exact annotations and input contracts choose among the eleven fixed types; targets, builders and physical build profiles never select or reselect semantics.
- The compiler validates lifetime topology and selects physical memory strategies. The build system supplies roots, target assignments and profiles, then stores the validated plans.
- Identical explicit semantic compilation inputs produce equivalent validated HIR, source diagnostics, public summaries and reusable semantic fingerprints in debug and release. The selected build profile is a downstream implementation choice, not a compiler-semantic input. Test selection is an explicit semantic mode. Builder-selected entries, packages and capability registrations can legitimately change semantics only by changing those explicit inputs.
- Builders/lowerers return output records. The build system validates, writes and owns manifests, conflicts and stale cleanup.
- Parallelism, caching and reuse preserve deterministic identities, diagnostics and output order.

## Selected command and capability surface

Bootstrap starts with a command selecting the artefact builder, build profile, tooling overlays, explicit inputs and target intent. Builder-selection source/CLI syntax and a Moth-native build-script design remain unsettled.

The selected builder does not supply or propagate a semantic numeric profile. It supplies its capability surface and exact typed primitive globals; compiler language policy owns the `I32`/`F64` literal defaults, while each source/input contract names an exact type. The build profile controls post-semantic optimisation/planning effort, instrumentation and physical representation policy, never AST/HIR semantic construction, static selection, source diagnostics, numeric constraints, interface summaries or mandatory access/lifetime legality. Observation-only frontend instrumentation may run earlier without influencing compilation. Explicit test compilation may supply additional source/test capabilities, but debug/release still preserve semantic HIR within that mode. `docs/compiler-design-overview.md` > `Exact numeric identities and physical representation` owns numeric values and compatibility.

The capability surface contains mandatory Core source roots, builder source-backed packages, binding-backed packages, import providers, runtime requirements, optional source kinds, primitive build globals and target-affinity/capability metadata. Directives are not part of it: the compiler defines every directive and every builder sees the same set.

Template constant scope is not a configurable capability. `.mtf` is a fixed compiler-supported source kind under every builder alongside `.moth`, so a builder cannot disable, reassign or substitute it. The compiler authority's Stage 2 source-kind section owns its implicit public-constant prelude. The optional source-kind registry supports plain Markdown `.md`.

The common builder surface registers the `@core/bytes`, `@core/html` and `@core/css` Core/MothSource roots through `SourcePackageRegistry` under every builder, including custom SDK builders. Only `@core/html` and `@core/css` contribute to the fixed `.mtf` prelude. Builders cannot register any package below the reserved `core/` prefix or add arbitrary symbols to `.mtf` scope. Their own source and binding registrations stay below the Builder-owned `builder/` prefix. The bare `@core` and `@builder` roots are not importable.

Compiler-shipped package files resolve once per process under one directory. The shipped set contains:

- Core source package roots `@core/bytes` at `packages/core/bytes/`, `@core/html` at `packages/core/html/` and `@core/css` at `packages/core/css/`
- the Builder source package root `@builder/web/site` at `packages/builder/web/site/`
- runtime JavaScript assets for the `@builder/web/canvas`, `@builder/web/graphics` and `@builder/web/page` binding packages under `packages/builder/web/`

That directory is `packages/` beside the canonical executable when it exists, which is the release archive layout, and otherwise the `packages/` directory of the source checkout that compiled the binary. The choice covers the whole set, so files are never mixed between an installation and the checkout. Shipped-set membership is explicit registration provenance, never inferred from the selected directory, a package prefix or a canonical symlink target. A host built on the compiler crate, including an SDK builder, ships the same `packages/` directory beside its executable when it runs outside that checkout. Missing structure, a file or directory read whose cause contradicts the installed layout (not found, permission denied, a directory where a file belongs or a file where a directory belongs) and source text that is not valid UTF-8 are typed `InfrastructureFailure`s reporting the incomplete package set when the compiler contributes the registration to that shipped set. They are never authored source diagnostics or a reason to read the file from elsewhere. Transient I/O such as descriptor exhaustion stays an ordinary infrastructure failure. Shipped sources are UTF-8 by construction, so undecodable bytes there mean a damaged installation; ordinary registrations keep the path-named non-UTF-8 source diagnostic.

Official executable environments provide the canonical Core catalogue through
official native or browser implementations, with documented host-capability gates
and unsupported outcomes. Custom builders may provide a subset of the optional
Core implementations without changing Core meanings or reserved names.
Official certification and managed Core-dependent package admission are separate
package-manager policies, not a consequence of a matching capability surface. The
[Lappet design](../crates/lappet/docs/design.md) owns native implementation policy.
Tooling overlays inspect the selected environment rather than owning another
runtime. The [Wasm optimisation authority](developer-docs/wasm-optimisation/overview.mtf)
owns optimisation goals and the separate Moth-profile/native-strategy choices.

Frontend names and builtins remain authoritative, and a builder supplies no directive names. Unknown directives, wrong-context uses and recognised unavailable capabilities receive distinct diagnostics rather than silent acceptance. Registries grant constrained powers, not arbitrary semantic callbacks.

Builder globals express stable semantic configuration. They never reveal a physical target, backend, OS or architecture through `$config`. Command target intent stays outside source-visible configuration. Tooling overlays extend analysis without becoming competing artefact builders.

The native builder emits core Wasm and Lappet owns its Rust host boundary. The HTML builder selects JavaScript or Wasm for reachable functions, then generates the needed JavaScript/Wasm interoperation. Static HTML/CSS output belongs to web build policy, not an extra language backend. Full-stack orchestration reuses these implementations without introducing server-only language semantics. Target-specific optimisation and validation use these fixed families.

## Project bootstrap

Each project or builder setting is one direct named insert in `@config.moth`, such as `[in project_name:docs]`. The [project config reference](docs/project-structure/project-config.mtf) owns the syntax.

### Self-contained `@config.moth`

When present, `@config.moth` is one build-owned compile-time source, not a semantic module and not importable. Its filename is reserved at the selected root, not a fourth module-root role. It produces no entry, HIR, runtime artefact or package interface. Bootstrap creates no config dependency graph, companion source set or second project scan. A genuinely absent file uses validated builder defaults and a directory-derived project identity without synthesising config source, spans or input declarations. A nested `@config.moth` stays inert unless bootstrap explicitly selects its directory as an independent build root. Case variants such as `@Config.moth` are invalid. Unmarked `config.moth` is an ordinary helper and `@config` can bind that helper, never the build-only file. Inspect the chosen file explicitly. A dangling, inaccessible or escaping symlink never selects defaults or another project's config. An admitted symlink target stays outside ordinary module and resource ownership.

The build system selects and reads the file and applies folded settings. It calls the named compiler config service with the source, capability surface, retained command-input spellings and typed programmatic/builder inputs. The compiler alone sequences preparation and folding. It resolves each input against its exact contract and returns folded fields, input-contract results, key locations and diagnostics. Retained exact package declarations leave the service in a separate build-owned handoff, never in folded values or provider bindings.

Completed config values use the compiler's ordinary constant projection. Applying them does not retain or reconstruct an expression graph. Source-span construction remains live for the later build validations described below, independently of the expression store's lifetime.

Each setting is received under the ordinary template slot rules for its declared type. Build consumers read the completed value and its authored locations. Config permits only its bounded compile-time source surface and publishes no ordinary module API. An omitted setting takes its default.

The source identity is registered upfront. Its live span owner survives config application and output-path validation on success and diagnosis, then freezes at the last producer boundary. The compiler/data-layout authorities define that handoff.

Allowed source consists of exact external package declarations, earlier private helper constants, explicit `$config` bindings and direct named inserts which supply project and active-builder settings. Helpers may use scalar/optional values, anonymous Custom Type constants, supported folded collections and folded templates. All authored constants use the ordinary `snake_case` naming policy, including helpers and input bindings. Settings introduce no bindings, so a helper may share a setting's name.

The exact external package declaration form described under [Project dependency declarations and resolver input](#project-dependency-declarations-and-resolver-input) is the only permitted dependency clause. It introduces no config binding. Reject all other dependency clauses before path resolution. Also reject authored file-value paths, runtime or mutable declarations, functions, executable scopes and regions, callback bodies, named support types, traits or reusable generics, public exports, unnamed output templates, page fragments, module-root directives, nested config sources and inactive-builder settings retained as a holding area.

Config-local helpers do not become declarations visible to project modules. Only specialised build interfaces publish folded settings. Synthetic single-file operations use explicit synthetic configuration without inventing source directives or implicit input providers.

`docs/docs/directives/directives.mtf` owns template-head versus source attachment, same-line directive stacking, unique names and operands. Source annotations target the immediately following construct, and documentation comments never create page output. `docs/docs/project-structure/build-inputs.mtf` owns the `$config` input contract. Direct named settings plus `$config` input contracts are the only config architecture specified here. There are no `$project`, `$builder` or `$html_builder` directives.

### Project settings

The compiler declares the project settings and the active builder adds its own. They form one flat set of names, so a collision is an invalid builder definition. `docs/docs/project-structure/project-config.mtf` > `Project settings` owns the complete project set and defaults.

`project_name` and `version` are optional. An omitted `project_name` derives from the exact final component of the selected directory and must validly parse as a Moth project identifier; it is never silently rewritten. An explicit `project_name` is a valid Moth project identifier. An omitted version means unversioned; no implicit `0.1.0` exists. A starter's `"0.1.0"` input fallback is not a setting default, and a same-named input contract does not supply an omitted setting.

Unknown and repeated settings are errors, as are misspellings and arbitrary metadata. `@project` publishes the predefined metadata values, with `project_name` published as `name`, not build controls such as `package_libraries` or the diagnostic limits. Reusable project constants belong in ordinary source/support packages.

Project discovery and compiler-control settings are fixed-only. Reject `$config` dependence in `project_name`, `package_libraries`, `template_const_loop_iteration_limit`, `const_work_limit`, `const_memory_limit_mb`, `max_errors_per_module` and `max_errors_per_project`, including through helpers. An equal folded literal does not erase input provenance. An ordinary project's optional `String` version may depend on inputs and need not follow ObVer. Exact external installations have the stricter identity contract below.

There is no `entry_root`: the selected directory is both the build root and the top of the discoverable source tree. The loop limit uses one compiler-owned default and resource-bound validator, independently of source literal ranges and numeric type selection.

### Bootstrap `$config` declarations

`$config` takes no operand and modifies exactly one following explicitly typed top-level compile-time `#` binding. Its name is the input name, its type is the contract and its initialiser is the fallback. Only a marked binding may omit an initialiser. It follows ordinary [source-directive attachment and stacking](docs/directives/directives.mtf), with the binding on a later line and each directive validating its own eligible target.

The domain is `String`, `Bool`, `Char`, `I8`, `I16`, `I32`, `I64`, `U8`, `U16`, `U32`, `U64`, `F16`, `F32`, `F64` and one optional layer around any of these types. Both `String` and `[Char]` specify the same text contract, including under `?`. The predefined alias is available at bootstrap and in selected source without a dependency. `Byte`, `Dec`, user-defined aliases, inferred types, other collections and records are excluded. Runtime/mutable bindings, parameters, fields, locals and multi-bind targets are ineligible. Ordinary constants still require initialisers. The build API can carry text as `PrimitiveBuildValue::String`. Publish it as a single Moth text type. Matching and semantic fingerprints use the resolved type, independent of spelling.

A non-optional binding without an initialiser requires an input. A fallback supplies the missing value otherwise. An optional binding without an initialiser and one with `= none` share the same normalised absence default. A present optional fallback stays present.

Bootstrap resolution order is:

1. Explicit CLI or programmatic input for that name.
2. A compatible builder-provided primitive global.
3. The validated declaration fallback or optional absence.
4. A required-input diagnostic.

Config fallbacks may fold the permitted single-file surface and earlier helper constants. They finish as a supported input type and retain normal same-file forward-reference errors. Resolution occurs inside config compilation before project settings are applied.

After resolution, numeric inputs are owned as values of their exact canonical type with a lossless value, and original input provenance remains available for diagnostics and dependency tracking. Existing semantic fingerprint domains include the exact type and canonical value; they do not use raw spelling or source location as a second semantic input.

Settings and ordinary helper constants neither supply nor block same-named inputs. Supplying an input binding to a differently named setting does not rename its contract. Project metadata publication and input resolution are separate systems.

### Command build-input typing

Repeated `--input name=value` arguments are split and classified before contracts are known; numeric values are not materialised yet:

1. Split at the first `=` and retain later `=` characters. Require a lower_snake_case name.
2. Recognise exact lowercase Bool, a complete signed whole-number literal, a complete decimal/exponent literal, a quoted Char or quoted `String` text, in that order. Retain the original numeric spelling and whole/decimal-exponent category.
3. Treat other text, including empty text after `=`, as `String`.

A quote-starting value must be a complete valid quoted literal. Report a malformed quoted value before applying any text fallback. Shared `moth-lexical` validates numeric grammar; once a concrete contract is known, it materialises directly to that exact destination with range/finite checks and no `i32`/`f64` intermediary.

Bare `none` is `String` text. Optional absence comes from omission/default resolution. A concrete typed `T` satisfies only a matching `T?` as present, with no numeric coercion or width conversion. In particular, `I32` does not satisfy `F64`; a retained whole-number CLI spelling may nevertheless materialise directly as `F64` when that exact input contract receives it.

For an input contract of type `U64`, `count=4_294_967_296` materialises from its spelling directly as `U64`. A contract of type `F32` can receive whole spelling `ratio=1` directly as `F32`; `count=1.0` remains a decimal/exponent spelling and is rejected by an integer receiver even though its mathematical value is integral.

Use explicit quotes to force `String` for ambiguous values.

```bash
moth build . --input 'label="true"'
moth build . --input "separator=':'"
```

Programmatic APIs supply exact typed input values. They retain their declared type/value rather than converting through a default numeric type; only exact `T` to matching optional `T?` presence wrapping is permitted. CLI numeric values retain spelling/category until the contract resolves. Unknown inputs are diagnosed only after the selected contract inventory is complete, not merely because config lacks a matching declaration.

### `ProjectGlobalsInterface` and `@project`

Folded project settings produce one immutable synthetic interface at permanently reserved `@project`. It publishes only predefined fields as namespace members, not all config helpers/inputs. `@config.moth` publishes no namespace of its own, so `@project` stays the only build-supplied project-global interface.

The compiler's synthetic-interface contract supplies stable member identities, folded values, field fingerprints and provenance without AST/HIR/runtime bodies. Classification is ProjectLocal and MothSource for provenance/capabilities, but the interface is not discovered as a source package.

Normal project modules and project-owned support packages may explicitly import it. Injection and direct re-export are forbidden. No child module, support package, alias, Core/Builder package or binding may claim its root.

Internal declarations may derive from project values while carrying project-context provenance. External facade policy rejects prohibited exposure. Field-granular dependencies drive reuse. Source locations and resolution origin remain diagnostic provenance rather than semantic fingerprint inputs.

### Source contracts and static specialisation

Selected-source `$config` contracts use the same exact input domain and explicitly typed top-level binding rule. Defaults are supported literals materialised directly for that declared type, plus `none` for an optional. A present literal may supply an optional default.

Names, projections, operators, calls, casts, templates, bracket literals, records and references to other inputs are invalid source defaults. This permits retained-literal classification and exact receiver materialisation before provider interfaces or AST evaluation, without a second general constant evaluator in Stage 0.

Preparation retains each contract's name, exact canonical type/optionality, required/default state, directly materialised default and source location. A boundary-wide barrier validates all selected contracts before module AST compilation.

Matching names agree on all those semantic contract properties. Explicit overrides do not excuse conflicting defaults. Same-file duplicates and no-shadowing rules still apply. Matching declarations in different modules share an input, not a local declaration identity.

Selected-source resolution order is:

1. The already resolved matching bootstrap contract, after compatibility validation.
2. Explicit input for a source-only contract.
3. A compatible builder global.
4. The common source fallback or optional absence.
5. A required-input diagnostic.

Project metadata is never an input provider. Each project/package boundary has its own namespace. Consumer inputs do not implicitly satisfy dependency contracts. Unknown explicit inputs are diagnosed after all selected-source contracts are known.

AST receives an ordinary folded constant. A Bool input uses ordinary `if`, with both branches frontend-validated before executable selection. Config values do not change source discovery, declarations, exports or graph topology. The compiler's static-specialisation section owns downstream suppression rules.

### Builder settings

The command already selected the builder, so no setting chooses a backend or runtime platform. An omitted builder setting uses its default. A legacy `name #= (...)` record under `project` or a registered builder name is diagnosed and never read.

The canonical project-config reference owns the setting set and defaults. The typed HTML settings owner checks domains such as URL style, origin path, non-empty language/present favicon and output-root containment/profile conflicts.

Settings consume permitted folded values without declaring inputs implicitly. An untracked favicon URL may be folded `String` text. Tracked resource paths belong in direct root builder slots because config has no source graph.

Project settings and builder slot values are separate destination sets. Their explicit document fallback rules do not create a generic cross-scope inheritance or merge system. Multi-builder configuration requires structural selection rather than silently ignoring inactive settings.

### Builder slots and entry roots

The builder SDK registers entry destinations on the same immutable surface as built-in builders. Registration checks names, shapes and package ownership. A direct insert demands its receiving export through the package graph without introducing a source binding. If a resolved alias makes the registered shape invalid, the SDK reports `InvalidDefinition`, not a compiler bug or an error in the insert. Only selected entries owe required destinations.

A builder can read the selected entries and their folded contributions in order, without running guest code. An empty sequence is a contribution; an absent destination has none. A choice value supplies its common fields and active payload. Its public schema describes every alternative and its defaults. Handles belong to one compilation. Shared storage and names are not persistent keys: the application supplies a key and resolves each reference against the definitions the entry includes.

An insert and its value can come from different files or packages. Use the insert site for where the value joined the entry, the producer site for the value itself and the member declaration for an unsupported field. A builder decides which schemas it can persist, including alternatives not selected by the current data.

An SDK builder can reserve a structural resource at an explicit relative output path. Repeating an origin at the same destination in one compilation requests one copy. A different origin, a byte artefact or a reservation from another compilation cannot take that claim. The SDK passes deferred sources to the central writer. It does not turn a logical path into a filesystem read or infer URL placement.

Before the first deferred read of a shared file, the resource registry checks the selected physical path and its recorded ownership boundary. Changing the bytes alone is valid. Withdrawing the marker or making an example private cannot authorise a new read through the old reservation. Live reads follow destination and manifest validation and precede emission. An existing semantic snapshot still supplies the original bytes.

HTML document metadata is not a root directive. The active builder registers a read-only set of named destinations. Each registration gives the destination's type, whether it collects content or takes one value and whether a selected entry must supply it. A direct top-level `[in name: ...]` or `[in name, value]` in `@entry.moth` is const-required and contributes to one registered destination. The compiler validates the name, checks the contribution against that type and records the destination, authored span, folded value and runtime insertion index in the existing fragment handoff. Text stays structural and other types arrive as owned folded values. Other bare direct `[...]` templates must likewise fold into static body fragments. Only a parameterless source `$runtime` directive on the preceding line makes a direct template a runtime body fragment, even when foldable. It uses ordinary source-directive attachment and cannot annotate a named builder `in` contribution. The removed direct `#[...]` and `~[...]` spellings have no aliases. The builder does not interpret source annotations or know their compiler-owned documentation identity. Nested or aliased inserts remain ordinary template composition.

The HTML body and the HTML builder's document destinations require `String`. The `routes` destination collects the nominal `Route` type of the site package. Emit a completed text value as `[..page]`. An ordinary `[page]` builds `[String]` and `[42]` supplies an integer where a character is required. Use `[:[42]]` to format it in a text body. The receiver cannot concatenate head values or stringify them. A package-defined node needs an explicit rendering call returning `String`. A nested slot never receives the root destination implicitly, including inside a plain scope. The `.mtf` adapter fixes its output as `String` independently of the importer.

The HTML builder interprets `title`, `description`, `lang`, `favicon`, `body_style`, `stylesheets` and `head`; the default body destination stays on the ordinary fragment lane. Scalar contributions concatenate in source order, and an explicit empty value counts as supplied. An absent title falls back through the route and then the project name with the configured prefix and postfix. An absent description emits no element, while absent language, favicon and body style use builder settings. Title text and attribute values are escaped. Each `stylesheets` contribution must identify exactly one tracked CSS origin, and the builder keeps the first contribution for each stable origin. Complete `head` contributions deduplicate after URL rendering and are inserted after built-in head content. Direct top-level templates annotated with source `$runtime` contribute only to the body; runtime named builder slots remain unsupported.

No root-purpose directive exists. Entry eligibility is a source-structural fact: a directory containing `@entry.moth` is an entry module. Empty, static-only and metadata-only entries count. `@mod.moth` and `@package.moth` never become entries. Importing a module or package never activates its entry. The HTML builder selects at most one directory-derived route per `@entry` directory and derives it from directory position, never from source activity, rendered length, a direct `in`, a special page filename or non-empty HIR. A project needs no homepage, and descendant-only entries are valid.

An entry's runtime-fragment counts and const-fragment facts drive fragment assembly and JS/Wasm emission. Named builder contributions keep their tracked resources live without a rendered-HTML scan.

### Fixed bootstrap order

```text
select command, builder, build profile and overlays
-> retain/classify explicit command-input spellings and exact typed API values
-> construct the compiler/builder capability surface
-> compile the config source, resolve its exact input contracts and apply folded settings
-> validate project library roots and resolve the declared exact external source-build closure
-> publish predefined project globals and resolved config input values separately
-> construct canonical source/provider graphs from the selected directory
-> collect and validate selected-source input contracts
-> materialise remaining CLI spellings directly to exact contract types and resolve all source inputs
-> compile dependency-ordered waves through the module service
-> atomically publish complete module/generated results
-> assemble success-only project inputs
-> select entry/package roots and exact reachable unions
-> validate link lifetimes, partition targets and validate physical plans
-> lower variants and emit owned outputs
```

Numeric values are materialised only after their exact contract is known; the compiler's `I32`/`F64` defaults apply only to unconstrained source literals. Source contracts resolve after discovery but before module semantics. The compiler document owns local semantic sequencing. The HTML planning section owns the detailed link-to-output order. `check` stops after applicable validation, before lowering and emission.

Structural `$feature` selection must use bootstrap-available facts and act before excluded source publishes graph or declaration facts. Selected-source input values cannot drive this pre-graph step. Feature declarations, predicate grammar and lexical exclusion remain open design.

## Source indexing and source sets

Stage 0 builds one canonical source index per project/package boundary from the selected directory. A directory project's source root is the selected directory itself; there is no configurable entry directory beneath it. A nested module can be compiled independently by selecting its directory as a new root. Single-file compilation is a separate synthetic-module mode.

The index inventories semantic roots and resource markers, nearest ownership, source-kind candidates, provider-owned files, logical source and namespace identities and path collisions in deterministic order. It assigns ownership before admitting source or provider candidates. Entry selection uses `@entry.moth` presence alone. Retained entry activity serves fragment accounting and link facts only.

A directory component below the selected build root whose final filename starts with `_` is excluded from the entire compilation: root files, helpers, `.mtf`, resources, check-only inventory, providers, dependency resolution, incremental watches and other discovered inputs. The explicitly selected root is exempt for that root component only. Check both lexical components and canonical ancestry so a visible symlink alias cannot reveal a hidden physical subtree. Retain independently justified non-source skips such as `.git`, `target`, `node_modules` and `.cache`; do not skip visible `dev`, `release`, `dist` or `build` by name.

Project-local support packages are structural facades, not library entries. A support facade at the selected build root also supplies the external project package surface when package assembly selects it. Validated package libraries stay outside ordinary source indexing, helper/package discovery, check-only units, physical file-reference admission and ordinary dev watch interest. Share the same lexical and canonical exclusions even after a failed package build. Index selected version directories only in their individual compilation boundaries.

### Owned source set

`OwnedSourceSet` contains recognised source files whose nearest owner is the module. It governs legal filesystem boundaries, collisions, diagnostic attribution, orphan detection and inventory identity. Ownership alone introduces no declarations.

A resource marker without a co-located semantic root takes its directory and ordinary descendants out of module source and provider ownership. Raw files claim no helper names, source slots or orphan checks. A nested semantic root restores module ownership for its subtree until the next ownership boundary. A marker paired with a semantic root leaves that module's source sets intact. `@config.moth` remains build-only and does not restore module ownership.

### Semantic source set

`SemanticSourceSet` contains the present semantic roots, reachable owned `.moth` helpers, selected supported content sources and other inputs explicitly classified as semantic by the selected builder.

An authorised `Content` view gives its document semantic membership and one preparation. No dependency clause or raw view adds a document to this set. A qualified expression's provider target follows the same provider-discovery, visibility and registration contract as an authored direct selection. It adds the provider to the graph without adding a file-local binding. Only this set contributes canonical module declarations, HIR, interfaces and link facts. Its contents determine the semantic source fingerprint.

Provider-backed explicit-extension files follow their provider's ownership contract. They produce binding interfaces and runtime facts, not ordinary module declarations.

### Check source set

`check` also diagnoses owned `.moth` files outside the canonical semantic set. Each orphan is a separate check-only source unit under its nearest module namespace, using the same provider interfaces and visibility rules. A check-only unit runs the same authored provider walk as canonical discovery, including every nested content source it reaches. Its cross-module and source-package facts are job-local provider bindings, never canonical graph edges.

A check-only unit cannot add declarations to the canonical artefact/interface or become a backend root/link input. It has a separate tooling fingerprint. This lets tooling inspect disconnected code without changing dependency semantics.

## Prepared-source orchestration

Stage 0 schedules compiler-owned tokenization/header preparation and retains its result for graph discovery and later compilation. It consumes structural provider/file references, input-contract shells and retained entry-root facts, passing the remaining syntax into the compiler unchanged. Stage 2 defines the payload and four reference classes.

A qualified expression occurrence (`@provider symbol` in an expression) contributes an early structural provider reference. Stage 0 uses it for source discovery and the same-module content worklist. Canonical discovery turns a cross-module or source-package target into a graph edge; a check-only unit records the same fact as a job-local provider binding instead. It selects one declaration at that occurrence and installs no file-local name, alias or namespace. A `.mtf` body's qualified occurrences likewise create provider facts for its synthetic `content` constant, at every nested content level a file value reaches; Stage 3 ordering and cycle handling remain compiler-owned.

Preparation happens once for a source in a preparation lane, then all consumers in that lane reuse it. A separate canonical/check-only analysis may use another lane without creating another physical source identity. Such work appends spans through the same live source-local owner. This is distinct from repeatedly parsing the same source to reconstruct graph or semantic facts.

An authored `$export` directive's immediate path operand is directive-owned namespace syntax. Every preparation lane, canonical or check-only, excludes that path row from structural provider references, structural file references and declaration-ordering hints, including when `$export` occurs in an invalid source context. The immediate operand is the optional-public-route adjacency rule, so the exclusion covers retained bodies, initializers, handlers, signature defaults, entry start-body ranges, grouped expressions and template heads without identifying a malformed directive's recovery boundary. Other path tokens keep the compiler's ordinary conservative discovery rules. A later AST syntax error does not retroactively remove those references. The AST statement, expression and template owners keep their canonical diagnostics. Top-level attached routes already carry the same consumed-row fact.

### Facade public-route prepublication

Stage 0 publishes declared public export routes before it builds consumer namespaces. A `@mod.moth` or `@package.moth` facade is prepared exactly once in its boundary, and the cache hands the same success or typed failure to that facade's later module walk. A diagnosed facade stays a cached failure, so an unavailable facade reports its own diagnostic instead of a not-exported route miss. Boundary reporting keeps package and project order.

The prepass follows this order:

1. Registered package namespaces.
2. Every registered package boundary's facade prepass.
3. Package inventories.
4. The project facade prepass.
5. Project namespace attachment, with reserved-root claims before route entries.
6. Project discovery.

A package boundary publishes its own facade routes into its module namespaces and retains its root support facade routes for external consumers, so route resolution does not depend on registration or discovery order. The project boundary attaches its route entries after package inventories, which preserves package-before-project failure ordering. A consumer discovered before its exporter still sees the declared route.

A route summary carries only the owned canonical `(facade, route)` claim and its authored `$export` operand span. It never copies a prepared interface, resolves a provider or publishes a semantic fact. Namespace construction uses the summary for exact edge selection, and the completed compiler interface validates members. In single-file compilation the synthetic project boundary has no graph prepublication pass. It resolves routes on the reached child facade, never by treating a grandchild directory as an implicit route. A directly selected facade publishes its own exports with their original declaration identities.

Source IDs and span-table freeze have separate barriers. Workers return live span owners on success and failure, including discarded speculative preparations, before fallible aggregation. The boundary keeps each owner until its last canonical/check-only producer ends. AST lookup borrows end before exclusive table installation and terminal immutable publication. A package interface may publish before its source lookup context freezes if check-only producers still remain.

These source ownership rules come from the data-layout authority. Direct-template bundles transfer their snapshots/live owners to the compiler service on success. Failed discovery finalises known sources at its terminal boundary. Retained earlier warnings keep the correct document context when a later document fails. Private discovery normalises provisional source identities once before publishing either outcome.

### Physical reference resolution

Stage 0 selects an owner and authorises each retained file request before opening the target or enumerating a pattern directory. A scoped resource claim selects its marked directory. Otherwise the request starts at the declaring module root, not the source file's directory. An ownership denial or miss never falls back from a selected claim to local files. Cached filesystem facts do not grant access to another consumer or role.

The [file-path reference](docs/resources/file-paths.mtf) owns the access rules. Local selection keeps ordinary module rights, including `Content` for supported documents but no file value for semantic `.moth` source. A scoped request is raw-only. It can select `.moth`, `.mtf` and `.md` examples unless the marked directory also contains a semantic root or reserved `@config.moth`. Then those extensions are protected even from metadata access. Deny a forbidden extension or `Content` request even for a pattern with no matches. An ordinary local `.moth` request keeps its no-file-value diagnostic without probing the target.

Ordinary subdirectories stay with their owner. A nested semantic root, support package or independent resource marker ends traversal. Reach a nested root only through its own eligible name. Check exclusions, exact spelling, containment and the authored and canonical file kinds, including an alias's target. Reserved files and their canonical targets never become file values. A pattern shares the directory listing but admits each matching member under the same rules, skips reserved names and returns members in portable name order. An unsafe, missing or unportable member fails the selection rather than disappearing from it.

Direct-file and standalone template requests keep synthetic scope. A directory template request first discovers documents under the selected directory, excluding raw examples. Each admitted document resolves files from its own parent directory. Synthetic resolution respects encountered lexical and canonical boundaries without searching above its root or publishing a project namespace. It grants no scoped resource names. Site-root strings, checked links and extensionless non-dependency paths create no physical input, regardless of compilation mode.

Synthetic discovery retains the boundary facts it encounters across the source closure. A later config link can invalidate an earlier import or a whole collection. Withdraw queued documents unless another admitted selection needs them. Run external providers only after their targets survive these checks.

Stage 0 may inspect filesystem metadata to resolve an eligible request. An authorised `Content` view admits the source for preparation through its ordinary adapter. Content, text and byte views read the payload. Metadata and URLs alone do not. AST consumes the resolved outcome without filesystem access. Stage 0 never chooses output paths, renders URLs or decides output liveness.

The build retains admitted physical input and watch facts separately from the compiler's stable origins and authored uses. A missing eligible target can retain a recovery watch without a semantic origin. A byte-source association publishes only with a successful module. One physical file can back several origins, but equal origins must agree on their byte source.

Content preparation, text and byte views, copied output and check-only preparation share the first version read of each canonical file, so their values cannot mix two edits. A registered external import provider still reads its own input. Reading a file for a compile-time value is not publication: only a live URL makes it an output.

Ordinary static `if` excludes no references from discovery. Executable folding cannot retract established graph/input validity. Structural feature selection, where defined, precedes publication of these references instead.

### Content-discovery worklist

Content sources may contain more references, so discovery grows the selected set until stable:

1. Seed from the module roots, dependency-clause sources and qualified-reference providers.
2. Prepare each newly selected source and consume its structural references, including qualified occurrences.
3. Add newly discovered content sources and resource inputs.
4. Repeat until no source is added, settling membership before header aggregation. The canonical module service owns subsequent binding and local declaration ordering.

Deduplicate membership by canonical source identity, not authored spelling. Keep every reference location for diagnostics. Multiple references reuse one content preparation. Repeated discovery is not a cycle. Actual synthetic-content dependency cycles belong to local ordering. Final order and diagnostics are independent of worklist insertion order.

Stage 0 never binds symbols, orders local declarations or enters executable AST/HIR/borrow analysis. Input contracts and entry-root metadata use retained facts, not a second scanner. Provider discovery that mutates shared identities/caches/tables stays serial unless it supplies deterministic worker deltas and remapping.

## Project and package topology

A **module** is a directory-scoped compilation/visibility unit rooted by `@mod.moth`, `@package.moth` or `@entry.moth`. A **package** is a named reusable dependency root. A **binding** is a typed bridge to an implementation outside Moth source. A **prelude** is implicit dependency policy, not a package kind. "Library" is informal.

### Module roots and entry roles

A rooted directory is one structural module with one `ModuleId`, one compilation and shared owned helper sources. It recognises exactly three optional authored root files, case-sensitively: `@mod.moth` is the normal API facade, `@package.moth` is the support API facade or external project package surface, and `@entry.moth` is the entry root. At least one present root makes the directory rooted, and a directory may contain any subset of the three, including all three. An entry-only directory is a valid module with no importable API.

`@config.moth` is reserved for the selected root's optional build-only config. A nested copy is inert. Unmarked `config.moth` keeps ordinary helper rules, so an `@config` dependency resolves it when present and never the build-only file.

`@resources.moth` is an exact, case-sensitive marker. It must be a regular file, not a symlink. Stage 0 validates that it contains only whitespace and ordinary `--` line comments during indexing, even if no consumer uses the directory. `-- [` begins an ordinary comment, unlike the structured documentation form. A marker assigns resource ownership, not a module role. Neither reserved file creates a module, interface or entry by itself.

Apart from these two reserved names and the three exact semantic roots, an authored `.moth` filename whose stem starts with `@`, `+` or `#` is a Stage 0 `InvalidModuleRootFileName` error, including inside a raw directory. The diagnostic names the invalid file and the three accepted root roles without inferring a replacement. Non-`.moth` files such as `@theme.css` and `+notes.mtf` follow ordinary file selection.

Each root file is a root-local declaration and visibility scope. Its top-level declarations are visible only in that file. Ordinary helper `.moth` files are shared, prepared once and cannot see any root-local declaration. A root binds helper declarations through ordinary dependency clauses and cannot import another root by a direct special-file path. Same-spelling declarations in disjoint roots remain independent. Every root claim must resolve to a distinct physical file owned by its structural module. Aliases to one canonical file, including across directories, are rejected before module identity or semantics.

The two facade roles carry declarations and function bodies but reject top-level runtime statements, direct fragments and builder-slot contributions. They publish individual declarations and strict direct-selection re-exports through `$export`, optionally under one facade-relative public route, with unmarked items private. The route changes the published path, not the declaration's origin or selected leaf. A bare `$export` can also select methods of a published local type. The compiler resolves these selections within the existing semantic source set. They add no provider, route, namespace binding or file discovery edge. Documentation comments and other eligible source annotations attach independently without changing `$export` visibility or granting entry output. `@entry` permits private declarations, top-level runtime, fragments and registered direct builder slots, but publishes no interface. Only `@mod` and `@package` are public facades.

The normal and support facades have separate role-qualified semantic origins and public interfaces. A successful artefact publishes exactly the interfaces its present `@mod` and `@package` roots declare in one atomic outcome. An absent facade publishes no placeholder interface. An `@entry` root publishes no importable API and is the only root with an implicit `start`, dormant runtime work, fragments and entry metadata. A dependency exposes declarations without activating any entry. Any diagnostic invalidates the whole module transaction, including every present interface.

Support visibility selects by the importing source's role. `@package` sources occupy strict support-consumer positions, while `@mod` and `@entry` sources occupy normal positions. An entry-only module can therefore be the nearest normal-position owner of a support-only module. A co-located `@entry` does not grant its `@package` facade entry privileges, and shared helpers must obey the intersection of the imports legal to every root that can consume them. Support facades cannot import their own facade, an impermissible normal sibling, their parent consumer or a same-scope support sibling.

The project-root `@package.moth` is the external project package surface. Every registered Core and Builder source package publishes its external API through a directly contained `@package.moth`, so `@mod.moth` alone is insufficient. Ordinary project modules keep every optional root combination, including normal-only and entry-only. A package surface never activates an imported entry.

### Module-root-relative dependency clauses

Source clauses resolve from the owning module root, not the declaring file's directory. For example:

```text
src/
  @entry.moth
  accounts.moth
  internal/deep/renderer.moth
```

`@accounts Account` in `renderer.moth` resolves to `src/accounts.moth`.

Parent components and `@./...` are invalid. Paths may traverse unrooted directories within the same module. A child module or support-package boundary ends traversal and exposes only its selected surface. `@child/internal` cannot bypass it. Scoped support packages are addressed by package name. Providers use an explicit owner without file-relative fallback.

One clause resolves one provider/module/package surface. Direct selections are flat binding names within it and create no independent provider edges. Interface binding consumes this Stage 0 namespace without probing ordered fallback candidates.

A source in a normal position may depend on owned ordinary files/directories, direct child modules' published surfaces, visible support packages, registered Core/Builder/dependency packages and explicitly permitted provider files. An entry-only child has no importable normal surface, so a dependency that requests one receives a missing-surface diagnostic rather than a fabricated interface.

Normal-position sources cannot depend on parents, ancestors, normal siblings, grandchildren directly, sibling descendants, unrelated branches or private files of another module. A child public surface re-exports deeper declarations needed by its parent. Normal-module topology does not rule out every authored cycle, so the graph validator reports any remaining cycle as a circular-dependency diagnostic.

### Scoped support packages

A support surface exposes a package named by its containing directory. A directory with both `@mod.moth` and `@package.moth` exposes its normal surface to its parent and its support surface to visible sibling scopes under the consumer-position rule:

```text
site/
  @entry.moth
  markdown/
    @package.moth
    parser/@mod.moth
    rendering/@mod.moth
  pages/
    @mod.moth
    article/@mod.moth
```

`@markdown` is visible to `site`, `pages` and `article`. Consumers see only its public facade, never private paths such as `@markdown/parser`.

For support package `S` whose nearest ancestor normal-position module is `P`, `S` is visible to `P`, normal sibling modules of `S` and their descendants. It is not visible above `P` or outside that subtree. A module with `@mod.moth` or `@entry.moth` occupies the normal-position owner role. An entry-only module gives its support descendants a legal normal-position ancestor without gaining a normal public interface. `S`'s private implementation descendants do not depend on their own facade. Same-owner-scope support siblings cannot depend on one another.

The support facade may depend on owned files, any descendant module in its private subtree, strictly outer-scope support packages and registered packages. It cannot depend on its parent, normal sibling consumers or same-scope support siblings.

For a paired directory, a normal-position parent imports the normal surface when one exists, while a normal sibling branch and its eligible descendants import the support surface. The support facade cannot use its co-located normal-position root's privileges. Selection happens when Stage 0 builds the namespace entry and carries an explicit surface and any exact public route on the dependency edge. Resolution never falls back from one surface to the other.

The same name may occur in disjoint scopes. Overlapping visible scopes are rejected with both locations. Direct normal-sibling dependencies remain outside the accepted topology rather than becoming an implicit fallback.

### Scoped resource roots

A marker assigns ownership even without a normal-position ancestor. Scoped access by directory name requires an ancestor with `@mod.moth` or `@entry.moth`. The selected build root publishes no such name. A marker alone satisfies no dependency clause, qualified declaration reference, re-export or registered provider request. It creates no graph node, compilation job or package assembly.

Apply the support consumer-position rule relative to the nearest normal-position ancestor of the marked directory. That ancestor and eligible normal sibling branches and their descendants may use the claim. A support consumer needs its own nearest normal owner strictly below that ancestor. Consumers in the marked directory's private subtree, above its normal owner or outside that owner's subtree do not gain scoped access. A shared helper must satisfy every consuming role. Normal local file access inside a paired module is unchanged.

Claims and file access end at each compilation boundary. A facade may export an already selected value under ordinary public-value rules, but consumers gain no filesystem access. An exact package alias exposes neither the package's resource claims nor its private files.

### Project package surface

A `@package.moth` at the selected build root is an ordinary support surface over that structural module. Package assembly may select it as the external project package surface, whether or not the same directory also has `@mod.moth`, `@entry.moth` or `@config.moth`. It is not a separate graph node or root-file kind. Only an external project package requires this project-root facade. Without it, the project has no external Moth package surface even when it has `@mod.moth`.

The project package surface never bypasses public boundaries, is invisible to internal modules, cannot import `@project` and cannot expose prohibited project-dependent facts. Provider edges ensure its dependencies compile first. It has no root runtime activation and no output route of its own.

`ProjectPackageAssembly` is a separate link plan over the selected project package surface, selected descendant interfaces, reachable generated functions and permitted runtime requirements. It never recompiles or mutates the facade. A project may be both application and package. Without this facade it has no external Moth package surface. A selected project package surface does not create or require an executable entry. Its package identity uses the `project_name` setting.

A registered project-local source package prefix must differ from the configured project package name. Both identities are keyed by that one project-local name, so reusing it would make unrelated module, declaration, const and generic origins equal. Stage 0 rejects the collision before package indexing, even when no module imports or calls either package. The diagnostic names the project name, the registered prefix and the package root.

### Namespace and collision policy

Dependency resolution has no precedence, nearest-match shadowing or ordered fallback. Reject overlapping visible identities among project globals, support packages, child modules, `.moth` files, internal directory segments, external project package name, Core/Builder roots and dependency aliases, including case-only variants.

Stage 0 registers each declared public export route as a namespace identity beneath its publishing facade. A route entry carries the owned exact spelling and the facade surface it names. Distinct names merge into one route, and a route keeps exactly the visibility of its facade. It creates no module, package, registration, graph node or artefact and never renames a leaf. A bare route dependency binds a shallow record of that route's direct members. A parent facade keeps exposing only root members, so it never gains a routed member or a recursive path such as `html.tables.cells`.

`core/` and `builder/` are reserved package namespace roots with one owning origin each. Core owns every registered path below `core/`, Builder owns every registered path below `builder/`. Builder registrations use an explicit path below the root, such as `@builder/web/site` or `@builder/game`. Neither exact root is importable, and ProjectLocal or Dependency packages cannot claim either root, including case-only variants. Registration rejects empty components, exact reserved-root registrations, case-insensitive equal overlaps, ancestor or descendant overlaps and cross-origin claims. The rule covers source-backed and binding-backed registrations alike, so the backing never changes namespace ownership.

Project-local structural claims reserve importable names and scoped resource names. A local facade, importable helper, alias or scoped resource claim cannot claim `core` or `builder` under case folding. Entry-only modules, their private helpers, directories containing only entry modules and plain asset directories stay legal when they make no such claim. An import whose first component is either root resolves only to a registered package, never to local source.

A separate exact-path rule protects registered source package identities. A distinct folder whose project-relative path matches a registered source package prefix, such as `core/html/` or `builder/web/site/`, collides even when the folder holds no importable surface. Comparison ignores ASCII case. An SDK-registered source directory below the selected project root compiles only in the registered package graph. The project retains its physical folder claims and checks its boundary. Installation at the package's own prefix counts as a single physical claim. A binding-backed package has no source module, so an asset folder at `builder/web/canvas/` or `core/io/` stays legal. An ancestor folder such as `core/` alone, or an unrelated asset directory, stays legal. Unrelated local `html/`, `css/`, `styles/` and `web/` folders also stay legal. Copying a source package folder to a non-colliding local path grants ordinary support-facade visibility rather than Core or Builder identity, while copying a binding asset folder creates no package.

Route publication rejects concrete overlaps eagerly, even when no consumer names the route. Reject a route that overlaps a different visible provider, such as a selectable child facade or one of its routes, a local source or child-module key or a registered package prefix, including case-only variants, with both authored route sites where they exist. A same-facade case-only conflict reports both `$export` operand sites. A private folder inside the exporter may share a route spelling because it stays private.

Two facades that share one visible key create an ambiguous base. Stage 0 marks the base and every route beneath it ambiguous instead of selecting a claimant by insertion order. Identical route claims from different facades behind that base stay latent, and the base and each such route report `MOTH-IMPORT-0006` when a consumer names them. A route behind an ambiguous base that overlaps a different visible provider, such as a selectable child facade or one of its routes, a local source or a registered package prefix, remains an eager concrete collision even when unused.

An exact declared route resolves before the hidden-directory guard and only to its facade surface. A route entry never acts as a bypass prefix: a deeper undeclared suffix, a route miss or a private path below the facade never falls through to physical source lookup. Under a registered prefix, an external consumer selects only `@<exact prefix>/<declared root support-facade route>`. Package-internal child-facade routes stay inside that boundary and never become external registrations.

A scoped resource claim collides with distinct overlapping visible claims, including helper and facade names, aliases, concrete public routes, registered provider and package prefixes and case-only matches. Only the resource and semantic surfaces of the same directory may share its root claim. A nested normal facade retains its declaration path below the marked directory without granting file traversal. Collision diagnostics retain both sites. Disjoint scopes and private directories which make no conflicting claim remain legal. The ambiguous-facade rules above still govern declaration lookup.

Only Moth source declares dependency names. `docs.moth` and `docs/` cannot coexist where each means `@docs`. Ordinary `docs.mtf`, `docs.md` and other explicit-extension file values declare no name, so they may share a stem with either.

### Package classification

Package origin and backing are independent:

| Axis | Values |
|---|---|
| Origin | Core, Builder, ProjectLocal or Dependency. |
| Backing | MothSource, ExternalBinding or HostBinding. |

ExternalBinding and HostBinding packages are both binding-backed and share the external package registry. A backend lowers or provides every ExternalBinding symbol itself. A HostBinding package is implemented by native Rust host functions registered through the builder SDK, so host requirement production names only HostBinding packages as native host imports.

Trust is a third, independent property of foreign implementation registration. Ordinary Rust host, browser JavaScript, WAT and WIT bindings are untrusted for absence-of-hazard proofs. Only compiler-maintained providers or approved vendored Rust libraries can carry trusted evidence, granted by a sealed compiler-controlled path and checked per callable. Trust alone promises no constraint: a callable can still use fast semantics, trap or fail. Source packages remain subject to ordinary Moth analysis. Trust does not change package origin, backing, managed package certification or an SDK builder's Core eligibility.

Approval covers the selected implementation and its target adapter together. Changing either requires reassessing the callable's evidence. A matching signature cannot transfer approval. If the selected provider does not match, reject the binding or treat its evidence as unknown before publishing any dependent guarantee.

For example, `@core/bytes`, `@core/html` and `@core/css` are Core/MothSource, `@builder/web/site` is Builder/MothSource, `@builder/web/canvas` is Builder/ExternalBinding, a builder SDK host package such as `@builder/game/platform` is Builder/HostBinding, a virtual Core IO package is Core/ExternalBinding, a support facade is ProjectLocal/MothSource and an annotated project JavaScript file is ProjectLocal/ExternalBinding.

Classification records provenance/implementation. It changes no namespace precedence, visibility, facade privacy, dependency syntax or receiver semantics. Source and binding registries remain separate because their discovery and runtime contracts differ.

Precompiled is a storage state, not another backing kind. A precompiled Moth Wasm artefact remains MothSource. An imported WIT component is ExternalBinding.

### Dependency package graphs

Each source dependency compiles in its own package graph, with its own config, private project globals, source index, immutable module artefacts, external facade and compatibility facts. Its private implementation never joins the consuming project graph or sees the consumer's `@project`.

Provider-target resolution keeps the declaring source's index, boundary-local `ModuleId`, namespace
vector and exact registered package prefix paired within the same compilation boundary. A package
module ID never indexes the project's namespaces. Canonical paths supply IO handles within the
selected index, not a build-global fallback for a missing boundary-local target.

Dependencies use the selected builder's frontend capability surface and the directly linked compilation's exact canonical numeric types. Compatibility records the Core/Builder interfaces actually used, their exact type identities and applicable language/ABI versions, not just a builder name. An artefact using removed profile-selected source types is incompatible and must be rebuilt or rejected, never numerically adapted.

An external facade may expose no declaration whose public semantic facts or reachable executable implementation depends directly or transitively on private project globals. This includes constants/defaults, types, generic templates and limits, trait evidence, receivers, all access/effect/lifetime summaries, generated code and compile-time-derived implementation facts. An exported function calling a private project-dependent helper is also prohibited.

Project-dependent declarations remain internal and unreachable from the external surface. Their dependencies still participate in implementation/compatibility fingerprints. Public projection and executable provenance come from compiler-owned facts, not source rescanning or implementation-only specialisation exceptions.

Each package owns its build-input namespace. Consumer CLI/programmatic inputs never supply dependency contracts implicitly. A dependency resolves its own config/defaults and compatible builder globals. Source and precompiled forms preserve this semantic model.

Project dependency declarations and file-local clauses have separate roles. A project declaration names a direct external package and may assign a local root alias before Stage 0 graph construction. Source clauses bind only already registered roots. They neither acquire undeclared packages nor expose transitive dependencies. Build-input contracts do not declare, alias or enable packages.

Canonical package identity stays separate from a local alias. Aliases affect binding/diagnostics, not artefact or resource-output identity, and collisions are checked before source compilation.

### Project dependency declarations and resolver input

An exact top-level declaration in `@config.moth` names one external Moth-source package, its complete ObVer build and an optional replacement root alias. It declares the whole package for later resolution, not a symbol or namespace for config evaluation. Use the [canonical dependency-path reference](docs/packages/dependency-paths.mtf) for syntax and the [ObVer reference](docs/packages/obver.mtf) for version rules. The name is one valid project identifier and one directory component. Core, Builder and ProjectLocal packages are not selected this way. Check repeated canonical names, reserved roots and duplicate aliases in authored order. Source clauses bind declared direct roots without version qualifiers. They cannot reach transitive packages or private files. A public route stays a view of the selected facade.

Validate `package_libraries` after config folding and before discovery. The omitted setting means `<project root>/packages` only. A folded `[String]` value replaces that default. An explicit empty collection disables lookup: diagnose the declarations at their authored sites without probing installations or falling back to the default. Libraries stay below the project root lexically and canonically. Reject absolute and parent paths, escapes, equal or overlapping roots and overlap with owned output. Neither `package_folders` nor implicit `/lib` discovery is supported.

For each declaration, probe `library/name/canonical-build` in every validated library. The resolver needs permission to list the immediate parent of each found entry whose exact stored spelling is checked, including required root files and relevant symlink targets. A successful named lookup alone does not prove spelling. Failure to list is an operational filesystem error, not a missing build. Names seen during spelling verification are not resolver candidates. No broader discovery, latest-version choice, compatibility fallback or root precedence applies. Two exact matches are ambiguous even when their contents match. Add a local-module hint only if the ordinary index already knows that name, never by scanning for one or on disabled lookup.

The selected version directory must contain `@config.moth` and a directly contained `@package.moth`. The package config supplies fixed `project_name` and canonical `version` matching the selected identity. Use the invoking project's validated libraries for the entire closure and reject attempts to set `package_libraries` in a selected dependency. Each package has its own config, private project globals and graph. Its config uses the active builder's schema and required settings, but its builder settings do not replace the invoking project's settings or control its outputs. Distinct selected trees cannot share or nest within each other or the already registered source package trees.

Bootstrap hands the same typed, immutable exact source catalogue to Stage 0 for CLI and builder SDK clients. Each selected build carries its canonical identity, root, private config, live config source owner and boundary-local direct bindings with their authored declaration provenance. Stage 0 constructs canonical graphs from this handoff and feeds existing public-interface, link and compatibility owners. The full exact build, including its label, forms part of stable package, artefact and resource identity. The alias and physical path are not identity inputs. Preserve deterministic graph order independently of search-root or directory-entry order. Exact numeric, ABI and capability checks remain in the existing compatibility owners. An incompatible artefact is rebuilt or rejected, not adapted by guessing.

The compiler resolves manually installed source builds without manager admission. The [package-manager design](../crates/lappet/docs/package-manager.md) owns acquisition, managed-package classification and admission. The compiler does not create global libraries, fetch or update packages, solve ranges or read lockfiles. A manager must consume the exact compiler-owned declaration and catalogue contract, not introduce a separate source grammar or resolver.

### Core and Builder source package graphs

Source-backed Core/Builder packages compile as separate immutable graphs under the same fixed language numeric contract. They do not receive the project's globals. Every registered source package publishes its external API through a `@package.moth` directly contained in its registered root, so `@mod.moth` alone is insufficient and an entry-only root is not importable. A co-located `@mod.moth` may still own a distinct internal normal-position scope. A missing facade is a structure diagnostic for an ordinary registration and a damaged-package-set `InfrastructureFailure` when the compiler registered the package as part of its shipped set. Shipped membership is explicit registration provenance: a custom or project-local root stays authored even under the installed `packages/` directory or behind a symlink, and a matching package prefix never confers shipped status. A collocated `@entry.moth` is allowed inside a dependency but never activated. Moth-native signatures keep exact canonical types such as `I32`, `U64` and `F64`; they are never rewritten to physical foreign carrier types.

A package needing project-specific compile-time input receives an explicit builder-owned synthetic interface declared in capability metadata. It is not `@project`, is never implicitly injected, carries provenance/fingerprints and makes the resulting artefact project-specific. Otherwise compatible pure package artefacts remain reusable.

Binding-backed Core/Builder packages remain virtual semantic interfaces without source module graphs.

## Deterministic scheduling and graph outcomes

### Compile waves

Stage 0 builds dependency-ordered waves. A source provider publishes before a consumer that needs its interface. Ready jobs may run in parallel only with deterministic identities and canonical delta merging independent of completion order.

For each job:

```text
ready module and completed provider interfaces
-> build compiler input and call the canonical service
-> inspect success, diagnosis or operational failure
-> on publishable success, merge string delta
-> merge path delta using the string remap
-> remap retained module/generated/resource payloads
-> atomically publish the complete result
```

Diagnosed jobs merge and remap their diagnostic identity data in canonical order without publishing semantic lanes. Source deltas merge in source order and module deltas in canonical module order. Warnings/diagnostics never follow worker completion time. Completed artefacts share the final boundary path lookup context when they retain its IDs. Report contexts freeze under the source/identity lifetime contract, including diagnosed outcomes.

Directory modules and synthetic single-file compilation use the same semantic service after their preparation paths. Generated convergence and local lifetime completion stay inside it. Later link planning validates cross-module and builder-lifecycle relationships.

### Graph compilation outcome

Graph outcomes separately retain successful artefacts, diagnosed modules and blocked modules. A blocked record identifies the required failed provider and is not a cascade source diagnostic by default. Blocked modules are not semantically compiled. Independent branches may continue and a shared failing module is diagnosed once.

Operational failure aborts the owning compilation through the ordered `InfrastructureErrors` result,
which contains typed `InfrastructureFailure` causes. A proven compiler bug also ends it, using the
compiler-bug boundary rather than an ordinary diagnosed outcome. Neither publishes partial semantic state.

A budget-stopped request is distinct from a diagnosed or blocked module. Unvisited work is neither successful nor diagnosed, gains no manufactured source error and cannot satisfy a provider, linkability or backend gate. A stopped graph records request-level stop metadata and never becomes a `ProjectCompilation`. A stop is recorded only after a real user error and actually skipped work. Reaching a limit exactly on the last available unit claims no skipped work.

### Diagnostic budgets and scheduling cutoff

`@config.moth` supplies two compiler-control settings, `max_errors_per_module` and `max_errors_per_project`. The project-config reference owns their defaults and validation. Config bootstrap validates both once and projects compact options. The frontend receives only the module allowance and the command scheduler owns the project threshold. Neither setting allocates storage in proportion to its value.

Before valid project settings exist, bootstrap uses the compiler defaults and gives config/bootstrap diagnostics no manufactured semantic module owner. Invalid configuration cannot partially install its own limits. Before and during module discovery, the request's project threshold governs early errors without inventing module identities for them. Directory discovery prepares every module before semantic scheduling and ends the request at the first diagnosed preparation, which returns at most one module allowance, so the threshold first changes admission after discovery. A synthetic single-file request compiles its source packages first and prepares its one module only if the threshold has not been reached. Every request, including a development rebuild, starts with zero counts and recomputes omitted settings from defaults.

After discovery, each module applies its own allowance under the compiler's `Diagnostic recovery and error budgets` rules. Check-only units attributed to one canonical module share its allowance. Generated failures belong to the requesting module transaction. A dependency package's module setting may govern its own modules, but its project threshold cannot reset the invoking command's total.

The invoking command charges each returned primary error once at its aggregation boundary, across selected project and source-package work. At each normal admission boundary, if the accumulated total meets or exceeds the project threshold, the scheduler admits no new compilation work. Already-admitted jobs finish under their own policies and every module-bounded result they return is retained. The total may therefore exceed the threshold, even in serial execution. There is no hard project result cap, global error quota, project-level truncation or forced cancellation.

For example, a returned total of 28 followed by a module with five retained errors yields 33. The scheduler admits no further modules and keeps all five of that module's errors.

A budget-stopped `build`, `dev` or `check` request leaves the unadmitted remainder of its selected graph unvisited and remains failed. The command policies below describe the complete work of an unstopped request.

The threshold is checked between actual admissions, not after eagerly enqueueing the remaining project. A cheap job description is not running semantic work. Parallel groups settle and merge canonically before any threshold-dependent admission. With serial module compilation, admissions happen at boundary entry, before each ready module after blocked dependants are classified, before each source package, before each check-only unit and before the synthetic single-file module is prepared. The only overshoot is the batch of the job already admitted. Directory discovery prepares files serially. File preparation runs in parallel only for a synthetic single-file module, and the module allowance is applied after its chunks settle in canonical order. A parallel module scheduler must define deterministic group membership and admission independently of completion order. Sorting race-selected diagnostics afterwards is insufficient. Counting stays at the scheduler owner, never in tokenizer, expression or diagnostic hot paths.

Stopped scheduling still returns and finalises every live span owner, identity delta and diagnostic context, including those of discarded diagnostics. Generated-request deduplication and atomic publication are unchanged. Successful scheduling adds only cheap policy state at its owner. CLI and editor display limits are separate tooling policy and never promise analysis the compiler skipped.

### Success-only `ProjectCompilation`

A linkable `ProjectCompilation` contains the canonical structure, project globals, successful module artefacts, generated sidecars and selected entry/package assembly inputs. Every artefact required by those roots has succeeded.

`build`/`dev` never invoke backends for a diagnosed required module, generated transaction or package surface. `check` may retain independent successes for analysis without presenting them as a partial linkable project. Graph structure prevents duplicate compilation/diagnostics rather than relying on renderer deduplication.

## Command and tooling policies

### `build`

Build compiles the union required by selected artefact entries, any selected project package surface, transitive source providers, required Core/Builder/dependency packages and generated work. It compiles the selected graph whether or not it has an executable entry. A project with a valid project package surface and no executable entry is a valid build target for a package-capable builder. It compiles normally and exposes its `ProjectPackageAssembly`. Build neither synthesises nor activates an executable entry. After successful compilation it performs link/target/memory validation, lowering and owned output emission.

The selected builder decides whether to publish a package artefact or return successfully without outputs. A builder that requires executable entries enforces that requirement itself. HTML application `build` requires at least one `@entry.moth` anywhere below the selected project directory and reports a no-entry diagnostic otherwise. HTML needs no homepage, and a package surface is not an implicit page. A command that explicitly selects a single ordinary `.moth` file or `@entry.moth` compiles it as a synthetic entry. A selected `@mod.moth` or `@package.moth` keeps its facade role, so the project has no executable entry.

### `dev`

The first build compiles the complete selected graph under build's entry policy. HTML `dev` inherits the HTML builder's entry requirement, so a facade-only project reports the same no-entry diagnostic as `build`. Subsequent requests reuse immutable successes under `Incremental and persistent artefacts`. Changed inputs invalidate the appropriate semantic, physical or output facts.

Development tooling launches the real homepage when present, otherwise the lexicographically first normalised entry route. It invents no homepage, redirect or route alias. Requests to an absent root retain normal missing-route behaviour.

Each compilation request uniquely owns its mutable worker state. A long-lived host may catch a compiler-bug unwind only at that boundary, discard all failed worker state and retain the outer service. Host state updates after the worker joins. No panic occurs while holding shared host-state locks and no partially mutated compiler context is reused. Operational failures use their typed result rather than panic catching. The data-layout authority owns the full isolation contract.

### `check`

Check compiles every discovered project module below the selected project directory, check-only orphan units, the selected project package surface and required packages/generated work. A declaration-only tree, a zero-entry project and a synthetic single-file root are valid.

Actual linkable roots receive the same selected-target and memory-plan validation as build. Check performs no backend code generation or output writing. Unsupported features in unreachable private functions impose no target failure.

The CLI checks against an installed builder surface. Rust hosts pass their own builder to `check_project` or `build_project`. Both resolve its definition once and run the same application validation on the selected assembly, including a facade-only project. Check-only consumers never supply application data. A build passes the validated result to emission without collecting or resolving the data again. A validation error can identify a primary source occurrence and related occurrences in other packages of the same compilation.

### Tooling overlays

Check and LSP-style analysis overlay the selected builder's capabilities. They may add diagnostics, lints, analysis output, tooling configuration and callable validation roots. They do not duplicate packages, source kinds, directives or binding metadata. Tooling metadata alone creates no artefact entry.

## MON tooling and static assets

The standalone Rust crate `moth-mon` owns the MON literal-data codec, with `moth::mon` as the supported convenience re-export of the same API and types. It consumes shared `moth-lexical` policies without depending on compiler or build services. Its ownership, schema and error contracts live in the compiler design's `Rust-only MON service`.

Callers own input IO and supply complete text or values plus a prepared exact schema. Compiler/build callers pass the exact receiver types required by their contracts. Independent Rust callers select explicit schema receiver types; neither path selects a semantic numeric profile. The codec returns owned results and performs no input/output writing. The codec is independent of builder, command, tooling overlay and compilable source kind.

A `.mon` file is literal data, not a compilable Moth source kind or semantic provider. It may be referenced as an ordinary resource under the explicit-extension resource rules. Parsing MON never discovers dependencies from its strings.

Reader and writer share the literal format and compatibility policy. The schema determines whether a collection uses bracket notation or quoted text. In particular, a `String` field or key always uses quoted text, including the empty value.

A static MON builder consumes the standalone codec and emits compile-time-known assets through ordinary resource planning, output records and manifest ownership. It needs no separate parser, resource registry or output writer.

## Generated-function boundary

Each module receives an immutable view of published generated identities/summaries. The compiler returns its completed generated delta atomically with the module result. Build code publishes, stores, places and reuses complete sidecars without mutating base/generated HIR or installing summaries.

Named Custom Type interfaces and exported anonymous constants carry their
compiler-owned transitive hidden-type closure, completed defaults and frozen
allocation graphs. Canonical origins include the enclosing specialisation
where required and survive import, aliasing and re-export. Build aggregation
remaps owned facts once and never reconstructs those types from syntax, field
names, donor-local indexes or rendered signatures. Ordinary private named-type
and project-provenance restrictions still apply.

The compiler completes native success/error channels, private failure rewrites and their final link-fact refresh before handing over the result. The compiler publishes nested callback receiving signatures, names, completed defaults, full return contracts and retention destinations using stable identities. Build code neither reinterprets those contracts nor reconstructs executable compatibility. Linking consumes the compiler's dependencies for reachable closure bodies. Module-local expression IDs, binding identities and capture storage never become build-level or cross-module keys. Frozen generic syntax/context remains compiler-owned and can support later materialisation after an earlier validation body's expression storage has been released.

Nested requests converge within the compiler transaction. They create no extra source jobs or wave edges. Cross-package instances belong to the consuming boundary and retain concrete canonical numeric types, evidence and applicable ABI/language compatibility. Active-request selection, semantic deduplication and diagnosed transaction rollback follow the compiler authority, not a build-side post-filter.

This boundary applies to generated Moth-source functions. A scalar-parametric binding already has a concrete external target in HIR. It needs no source job or generated sidecar. Reachable calls select only an explicit adapter for their canonical instance and target. Aliases and re-exports do not multiply helper demand. An absent mapping on active work is a capability diagnostic, not a source-inference input or permission to use a different target.

## Entry and package link planning

### Entry candidates and selection

Entry candidates are exactly the project-local modules with an `@entry.moth` root. Presence is the only selection fact. Empty, static-only and metadata-only entry roots are eligible, and ordinary files, `@mod.moth`, `@package.moth` and private dependency-package roots never become application entries. Entry selection and route derivation consume Stage 0 structural facts and completed artefacts, never authored activity, non-empty HIR or rendered length.

Entry selection may be empty. An empty selection creates no `EntryAssembly`, and the selected builder decides whether the project is a valid output target.

An entry module may support multiple entry assemblies under a builder's contract. The HTML builder defines at most one directory-derived route entry per `@entry` directory. A root-level entry maps to `index.html` and a nested entry maps to `<directory>/index.html`. No filename-derived page identity or arbitrary route override exists.

### Entry assembly

An `EntryAssembly` selects an already compiled entry module's dormant start, runtime/static fragments, folded builder-slot destinations and entry-owned runtime requirements. It activates only that `@entry` root, never provider roots reached through dependencies. A present entry needs no non-empty body or fragment to be assembled.

Assembly triggers no local parsing, typing, generic inference, HIR construction, borrow checking or local lifetime analysis. Subsequent link-level lifetime validation still instantiates the completed summaries with actual roots/lifecycles. The compiler owns the entry's non-exported contract: built-in `Error!` alongside its fragment-collection success slots, including for a synthetic single-file root. Builders consume the typed outcome and add no error-fragment channel.

### Package assembly

`ProjectPackageAssembly` selects the compiled project package surface, descendant public interfaces, reachable generated work and permitted runtime requirements. It changes neither visibility nor public-boundary privacy. A package diagnosis prevents publication/lowering without mutating base artefacts.

### Per-function reachable unions

Build planning computes exact reachable unions from compiler-owned per-function link facts plus selected non-executable metadata. The compiler document owns the fact inventory. Module-wide indexes may accelerate traversal but never replace those facts.

Resource-bearing exported constants and selected static metadata can contribute without executable functions. Generated requests are completed materialisation dependencies, not calls invented by the linker. No source, AST or dependency grammar is reopened to discover runtime requirements.

### Target-validation roots

Explicit roots include an entry's active body, its linked call graph, reachable generated functions, externally callable package exports and additional callable roots from the builder/tooling contract.

The compiler validates those roots against build-owned target assignments. Check uses the same planning semantics, then stops before lowering. Root selection and target partitioning never change source semantic identity.

## HTML project builder

The HTML builder owns directory routes, document assembly, browser-runtime policy and mixed JavaScript/Wasm partitioning. These are builder contracts, not core language semantics.

### Entry and fragment assembly

For each selected entry, the builder plans:

1. Activation of that entry module's compiled dormant root.
2. Bare direct `[...]` fragments at their recorded runtime insertion indexes and slots for direct fragments annotated with source `$runtime`.
3. Exactly one invocation of the active entry through the selected runtime path.
4. Runtime fragment publication in source order, only after that invocation succeeds.
5. Resolution of the entry's builder slot plan and route HTML and companion outputs from that plan and the directory route.

The builder slot plan interprets the registered named fragments once. It produces scalar metadata, deduplicated stylesheet `href` values in first-origin order and deduplicated complete `head` HTML. The JavaScript and HTML-Wasm document paths consume the same plan, so metadata, link order and body output stay equivalent.

This is generated runtime behaviour, not execution during semantic compilation. Plain JavaScript and mixed output share one ordinary fragment insertion contract. HTML entry fragments produce `String` values and retain structural resource/site-root pieces until their normal output context resolves them. Event registration, delivery and teardown belong to the consuming library or runtime.

The generated caller branches on the entry's typed outcome. Only success publishes that invocation's runtime fragments. Failure leaves static HTML in place and does not undo earlier explicit IO. Release output shows a fixed safe notice, never application `Error` markup. Development presentation stays local to the failing invocation and does not fail the completed compilation or other entries.

The compiler owns the entry's signature, checks, failure mapping and explicit result control flow. The builder owns the generated caller and terminal presentation. It consumes the typed result and does not reinterpret HIR or catch ordinary Moth errors as host exceptions.

On error, the generated caller reports one unsuccessful invocation and stops normal startup completion. There is no automatic retry, later-statement continuation or rollback. Propagation does not print at every layer. A terminal host writes to standard error and exits with a nonzero status independently of `Error.code`; code zero remains valid error data. An embedding host delivers the failed outcome to its owner. A test runner records runtime failure unless the expected outcome matches it. These rules apply to existing hosts. They do not require a new CLI runner, server-side renderer or embedding API.

Compile-time diagnostics, compiler operational failures, compiler bugs and a compiled program returning `Error` stay different lanes. Reporting a browser entry failure does not fail the completed compilation.

Runtime fragment results for one invocation stay staged until success. On error, discard unpublished results and never read undefined success slots. Staging is not a transaction over the DOM or application state: earlier explicit IO, title changes and host calls remain done. A wholly static page does not gain mandatory runtime code merely because the entry contract permits `Error!`. Wrappers stay reachability-driven. An error handler covers this invocation only, not later callbacks.

Release presentation uses a small generic startup-failure notice, escaped as text and independent of the failed application template. It does not place the raw application `Error` message in public page content. Development presentation is specified under `Development entry-error reports`.

### Development entry-error reports

In `moth dev`, an entry `Error` must be unmistakable even when the static page succeeded. Reuse the existing compiler-error presentation: a prominent view covers the affected page and retains hot reload, with a distinct runtime title and category. A console-only report is not enough.

Report in the affected browser and the server terminal. Reuse dev-client injection, origin-aware routing and error-page rendering. The browser-to-server report is the only added path. It carries entry, build and invocation identity, plus bounded category, message, code and available source information.

The protocol is dev-only and same-origin. Treat browser input as untrusted. Validate kind, shape, `U32` code, current build, and membership in the published generation's validated HTML entries. Bound payloads and per-client reporting, escape display text and terminal control characters, and reject malformed or stale reports without panicking the server. Respect the configured origin prefix. Do not accept arbitrary HTML or compiler-ID payloads. A reporting failure must not recursively invoke the reporter.

A runtime report does not change global build success, block other entries or give other tabs a compile-error page. Deduplicate by build, entry and invocation. Ignore old-build reports. Clear the originating view on a fresh page invocation through normal reload. Do not clear a failed invocation merely because a compiler rebuild succeeded elsewhere. If the network drops, keep the local browser view and console report and do not retry application startup.

Each development build uses a fresh worker. Compilation, recoverable [output publication](#output-ownership) and report freezing run without a `DevServerState` lock. Only successful compilation reaches the writer. After a successful worker returns, the host captures served bytes outside the lock. It publishes those bytes and matching success metadata under one short lock. HTTP captures both from the same immutable snapshot under the lock and sends the response after releasing it.

A failed compile leaves disk untouched. Writer failure, compiler bugs and snapshot or report failure publish the failure page and version without replacing the previous served bytes or metadata. A failure after disk commit does not undo the commit. The watcher stays active and the next build uses a fresh worker.

On failed builds, page responses use the current failure page and failed build version. Files and
generated HTML files remain available from the last-known-good snapshot.

The shipped `moth` binary includes this host, so root `[profile.release]` and `[profile.profiling]`
use `panic = "unwind"`; debug/test policy remains unchanged. The unwind policy lets the owning worker
boundary render compiler-bug reports and discard failed worker state. The failure and worker
contract is defined in `docs/compiler-data-layout-design.md` under `Tooling host isolation`.

A page from generation N can fetch JavaScript or Wasm companions after generation N+1 publishes. Each response captures one generation, but separate requests do not pin an output batch. Reports retain the page's generation N and the server rejects them as stale after N+1.

Recovery uses a generation handshake, not multi-request asset pinning. Every served page, including diagnostics pages, carries its exact generation as text. Each event-stream connection registers before it reads the published generation and announces that generation first. A later publication wakes registered connections to announce the then-current generation, so no publication falls between the snapshot and the subscription. The browser reloads only when an announced generation differs from its page's. A page that missed a broadcast therefore catches up on its next connection or reconnection, and reconnecting to the same generation never reloads. Transport loss neither reloads nor retries application startup. The event stream serves same-origin pages under the configured origin prefix and grants no cross-origin browser read access.

Faults that escape the generated startup lifecycle wrapper, including owned Wasm instantiation, use a separate category. This covers only work that wrapper invokes or awaits. It adds no Moth async surface, global `window.onerror` hook or global unhandled-rejection capture. Unrelated scripts, extensions and later callbacks stay outside scope.

Three outcomes stay distinct:

- Entry Error: the entry returned its declared `Error!` outcome.
- Assertion failure: compiler-owned assertion identity identifies the fault, including through generated calls and glue. Never match message text.
- Unexpected startup fault: another exception or trap escaped the owned wrapper. It may come from generated code, a host binding or runtime setup. Do not label every runtime exception as a compiler bug.

Unknown faults remain unknown startup faults. Normal typed errors use explicit result branches, not this interception path.

A module that is not selected as an entry emits no independent page, but its reachable declarations, resources and runtime requirements may contribute to another entry/package.

The canonical entry-config and HTML-routing references own document defaults and the builder slot contract. A present title contribution overrides the route/project fallback and receives the initial builder prefix/postfix. Absent fields use documented defaults and an explicitly empty contribution differs from an absent slot. Escape title text and attribute values in their output contexts. Each `stylesheets` contribution must identify exactly one tracked CSS origin; the builder keeps the first occurrence of each stable origin and renders its URL for the output page. Complete `head` contributions deduplicate after URL rendering, and authored `head` HTML follows built-in head content without escaping or whitespace flattening. These rules do not form a generic schema merge system.

Runtime `io.set_title` sets the title of the current user-facing host surface and requires an advertised title capability. HTML-JS advertises it and realises it as the live document title. The call changes live title text without reapplying initial prefix/postfix, changing routes, mutating builder slot metadata or rewriting static outputs. A JavaScript host that doesn't advertise the capability receives the same explicit capability rejection as another unsupported target, never a silent no-op.

### Mixed-target planning and validation

The fixed dependency order is:

```text
entry/package roots and exact reachable facts
-> instantiate lifetime summaries with builder lifecycle roots
-> validate complete lifetime topology
-> complete intervals, frontiers and epochs
-> publish backend-neutral memory requirements
-> compute target affinity and deterministic partition
-> validate assigned targets and cross-target edges
-> create candidate physical-variant scopes
-> refine target/profile families and layouts
-> revalidate affected family-edge facts
-> select and validate the physical memory plan
-> combine validated memory-plan and structural-URL identities
-> complete the physical-variant key
-> lower the validated variant
-> verify collector-free artefacts where required
```

The compiler owns topology, target validation and physical strategy decisions. The builder supplies lifecycle roots, partition and output context, then orchestrates the services. Shared topology/requirements are target-independent. Refinement and physical plans are per variant. Every variant retains the same canonical source numeric semantics; build profiles and targets do not reselect types.

Output-context policies must be available for target capability validation. Concrete URL maps must be validated before final variant identity and lowering. These are build-owned inputs, not decisions delegated to the memory planner. Check performs applicable context, target and memory-plan validation without lowering/output. Output path/conflict validation precedes resource content IO under the resource/output contracts below.

Partition rules:

- The entry body is JavaScript-owned.
- DOM, browser, project JavaScript and other JS-required dependencies force their containing function to JavaScript, propagating backwards to transitive callers.
- Neutral console IO does not force JavaScript. Remaining supported functions default to Wasm.
- Wasm-owned Moth functions cannot call JavaScript-owned Moth functions after propagation. JavaScript-owned functions may call Wasm through generated wrappers.
- Every assignment records its reason. Capability metadata, not package-name checks, supplies affinity.
- Partitioning is independent of development/release mode and leaves canonical HIR shared.

Source cannot inspect partition, target, OS or architecture. Unsupported numeric or aggregate runtime features are rejected through target contracts rather than silently weakened or assigned different semantic widths.

Custom Type common fields, active payloads, hidden identities, frozen graph
materialisation and mutable pattern aliases keep one semantic contract across
the partition. A selected Wasm path requires the corresponding aggregate and
alias capabilities. Source unification alone supplies none of that lowering.
The compiler owns target rejection and the validated physical field mapping.

### Physical variants

A physical variant is a target-specific implementation of one selected assembly/function set with validated layout, runtime and memory decisions. Deduplication applies only after all required plans are validated.

An HTML Wasm variant is one entry bundle containing the selected Wasm-owned reachable Moth closure across semantic modules. A semantic module is a compilation/visibility boundary, not necessarily a Wasm binary. Separately emitted Moth-source packages use native Moth linking/ABI contracts, not WIT.

The complete conceptual key includes:

- stable entry or package assembly identity
- selected concrete function set and target assignment
- build profile
- ABI and layout identities
- runtime capabilities and relevant backend configuration
- validated memory-plan fingerprint
- relevant normalised resource URL map and site-root rendering policy, or their fingerprints

The selected HIR already carries exact canonical numeric identities. They are language/interface facts, not another physical-variant profile key.

Reuse requires equality of this full key, including assembly identity. Matching function sets or pre-plan layouts alone is insufficient. This rule defines no extra equivalence between distinct assembly identities. One source function may be JavaScript in one entry variant and Wasm in another.

The memory fingerprint normalises the refined family graph, strategies, inferred/declared placement, affine-responsibility transitions, retained-edge obligation transitions, hidden destinations, REC representation, cleanup/destruction and physical coalescing. Process-local/donor-local indexes are never hashed directly. Coalescing is complete before validation/fingerprinting, not a late lowerer decision.

In the mixed-target design, JavaScript wrappers call the selected Wasm closure, emitted once as an entry bundle. The implemented HTML-Wasm lane instead emits selected Moth work in `page.wasm`. Its `page.js` starts the Wasm entry, supplies the required browser imports and presents runtime fragments. It contains no second Moth lowering or JavaScript fallback. Runtime instances remain page-local even when compatible output bytes are reused. See the progress matrix for supported variants.

### Link planning and lifetime topology

Link analysis instantiates local summaries with builder lifecycle roots before target assignment. It carries shared validated topology and backend-neutral requirements, not one project-global physical memory plan. Linking does not reopen source or mutate HIR.

Page, mount, request, frame and arena roots are lifecycle inputs when a consumer contract defines them, not exceptions to source memory law. They let storage outlive a lexical function only when the ordinary single-owner and retained-edge outlives rules hold.

Caller/link analysis derives concrete cleanup frontiers from exported effects, aliases, retention domains, future edges and lifecycle roots. Exported summaries stay canonical and carry no donor-local family/region/counter/frontier IDs. Topology-relevant implementation/link changes invalidate affected assemblies.

### Memory-strategy plans

For each target-validated candidate, the build system supplies profile, capabilities, shared topology and requirements to the compiler memory planner. It stores the resulting `ValidatedMemoryPlan` without selecting strategies or deriving cleanup/count transitions itself.

Compiler and memory authorities own plan contents, refinement fallback and publication invariants. The validated plan fingerprint participates in the complete physical key. Shared topology can remain reusable when only a target/profile representation changes.

### Backend capability metadata and collector-free verification

A backend declares whether it supports collector-free release lowering. This is capability metadata, not a source-visible no-GC mode or config field.

A full-control release backend realises every topology accepted by semantic and target validation without a tracing/reachability collector. Physical-planning imprecision cannot become another source rejection or collector fallback. Debug/development may use GC for simpler lowering or instrumentation. GC-native targets may use their host collector in any profile. These choices preserve mandatory access/lifetime legality. Exact numeric semantics are common across backends; reachable-operation capability validation independently rejects unsupported operations without selecting different widths or changing source legality.

After lowering, a builder may verify that an artefact contains no tracing runtime. That reports an output property without changing source legality or behaviour.

### Structured task execution

Channel execution uses builder-owned execution lifecycle roots, one cooperative
scheduler per execution instance and compiler-validated task, channel and
host-registration requirements. The builder supplies capabilities and lifecycle
inputs, not source suspension or ownership decisions. Target validation checks
reachable suspendable calls, dispatch targets and cross-target edges before
physical planning. A host callback publishes a bounded completion or independent
value and schedules a wakeup without re-entering an active guest. Stale or
cancelled completion identities cannot resume a destroyed instance.

The HTML entry remains active until its invocation and owned descendants settle.
Normal return joins; failure cancels and joins before delivery. Existing
success-only runtime fragment publication applies to the complete invocation,
not each suspension. Explicit live host IO is not rolled back. Long-lived page
execution and host teardown use actual builder roots and explicit registration
cancellation, never an invented global lifetime. Synchronous-only entries do not
require a scheduler. The Channels source reference and compiler/memory handoffs
own semantics; precise portable continuation and host ABI details are settled
at the implementation architecture checkpoint before full Wasm lowering.

### Runtime and memory

Each page owns one runtime instance and one memory for its native Moth Wasm entry bundle. The bundle imports that runtime memory. Runtime bytes may be emitted once and instantiated separately for each page.

WIT components remain foreign bindings with private runtime memory and closed value-conversion profiles. Their boundary does not require shared page memory. Separately emitted Moth-source package artefacts remain native Moth packages, not implicit components.

Wasm lowering consumes the explicit function/import/export/capability/layout and validated memory plans. The runtime supports allocator, inferred/declared-region, REC counter and destruction-plan requirements selected by those plans. Lowering encodes planned obligations/discharge sites rather than inventing generic retain/release operations.

Wasm LIR is structured and backend-owned, not another frontend semantic authority. The architecture has no durable dispatcher-loop backend, per-semantic-module memory, `moth_start` export, helper-export booleans or unconditional `I32`-to-`i64` bridge. The numeric backend contract governs exact `I64` and `U64` lowering.

### Lowerer use cases

The HTML JavaScript lowerer emits the selected function set and demanded runtime helpers. Shared entry assembly owns fragment/document behaviour. JavaScript glue and external imports follow only that entry's demand. HTML-Wasm startup JavaScript is a distinct bootstrap, not another lowering of the entry.

A standalone JavaScript request may explicitly select all HIR functions. The standalone Wasm backend owns HIR-to-Wasm-LIR lowering, request validation, runtime contracts, binary emission and backend debug output. HTML-Wasm orchestration wraps that backend rather than becoming another compiler pipeline.

### Scalar WAT in HTML-JS

The HTML builder registers `.wat` as a dependency provider. Stage 0 owns its boundary, portable identity and build-local cache. A resource expression still refers to the original file: a bare file gives its URL and `::Bytes` selects its bytes. The provider reads bounded UTF-8 text once. It uses the locked `wast` tooling already used by the workspace for core text assembly, preserving syntax offsets without adding a second WAT grammar or an external assembler. The compiler's `wasmparser` validates the assembled module against the scalar profile before registration. There is no module execution during compilation.

The ordinary binding has shared scalar arguments and at most one fresh result. Signedness comes from the annotation, not the carrier. The only helper import is the registered `@moth/scalar` `min_i32` leaf. It uses the same preparation path without a resolver for further imports. The provider retains the assembly and export ranges once across aliases. Its implementation fingerprint covers the annotated source, adapter and feature profile version and the helper fingerprint. A source change triggers normal project rebuilding. An embedded helper change rebuilds the compiler.

Only reachable bindings claim generated Wasm outputs in the site-wide conflict plan. The writer receives assembled bytes rather than a deferred read of the WAT. Existing page module imports wait for glue to instantiate the leaf and then the consumer before synchronous calls. This is a foreign asset route, not partitioning or direct Wasm linkage. An explicit HTML-Wasm request still rejects these external calls.

Compiler-owned Core Math kernels use the same validated asset and
readiness path without entering the authored dependency graph. The
issuing registry identifies the exact scalar instance and any attached
WAT adapter. HTML-JS uses that adapter in place of the JS helper for the
covered concrete selection call. The builder collects demand from emitted
calls across the entry and linked modules. One validated asset per
demanded scalar serves `min`, `max` and `clamp`, with a single output
claim across entries. A file's source and versioned adapter contribute
to physical implementation identity, not semantic instance identity.
There is no Wasm result adapter for Math's `abs` error channel and no
direct Wasm mapping for these kernels.

### External JavaScript

Build-wide provider emission deduplicates runtime assets, module specifiers and shared provider files. Select these from each page's emitted calls after numeric proof lowering. A checked handler can remain in the entry import union without requiring a deployed file. Entry-level glue contains only wrappers, import preambles and import-map entries required by the selected JavaScript bundle.

Each glue module is named by a stable hash of its final source and emitted under `_moth/js/glue/`. Entries whose glue is byte-identical share that one file, and each page imports it through a URL rendered for its own address. Different bytes under one hash-derived path are an internal failure, never a silent choice. Only generated glue shares paths this way. Other repeated builder outputs keep the strict duplicate-path diagnostic.

Direct builder bindings and provider-created bindings share stable binding identity and runtime asset policy. No per-entry scan recreates source dependencies.

Imported JavaScript parser failures remain typed source diagnostics. The provider registers the already-read JavaScript text with the boundary source owner through its provider context, so an annotation failure renders its exact range in the `.js` file. The Moth import request's span stays a related site, and a missing `export` also labels the declaration. The JavaScript module path and annotation-binding facts stay typed.

Foreign `@moth.sig` annotations use concrete braced head-only signatures within their own bounded ABI. They cannot claim a linked scalar parameter, trusted evidence or an official adapter. Moth-facing names follow their resolved source category, while host export and implementation identities keep their host spelling. A registered Wasm projection lowers validated operands directly and needs no host import or provider asset. It does not implement the separate WAT file-provider contract.

Selected external module exports require a definition and applicable lowering in their issuing registry and matching entry metadata with a JavaScript or prepared Wasm runtime asset. Glue preparation checks these closed inputs before source emission. Missing candidates, absent assets and wrong asset kinds identify inconsistent validated metadata, while valid non-module helper lowerings need no wrapper or provider asset.

Compiler-owned scalar JavaScript files ship inside the compiler. Registration checks the closed manifest against each file's callable export and named helper imports before exposing the package. A helper must precede its users in the manifest. This private module set is not part of the ordinary JavaScript provider's runtime namespace. A binding's physical compatibility includes its versioned adapter and transitive implementation sources. After lowering, each page links the files needed by its emitted calls once in dependency order across entry and linked modules. A change to an embedded file rebuilds the compiler, not the public Moth signature.

### Resource emission

The HTML builder assigns URL contexts, plans exact resource outputs, deduplicates origins/sources/reads and produces resource warnings from semantic use locations. It returns ordinary output records. The following section owns the general resource contract.

## Resource linking and output placement

### Graph activity versus emission

Prepared-source orchestration registers graph-active inputs and watch interests before reachability. A resource unused by any selected output remains watchable but is never read for publication, hashed or emitted. Content-source compilation and ordinary resource-byte IO are different operations.

SiteRoot is a structural string piece, not a resource. It has no origin, byte source, filesystem target, watch record or resource-union membership. Builders render it from the final consuming artefact's project-origin policy, including when it arrives in a dependency's exported constant. Resource URLs carry that origin only for a page which answers at two depths.

A reachable site-root use requires an explicit policy or target rejection. The backend never guesses `/`. Separate site-root-use facts from functions and metadata drive capability checks, physical specialisation and static rerendering. Changing origin policy invalidates affected physical/output variants, not public semantic interfaces.

### Boundary-wide source registry

One build registry aggregates project, source-package and provider resource results within the consuming compilation boundary. It has one record per stable semantic origin and one byte-source record per canonical file or generated payload.

Several origins may share a byte source. Equal origins must agree on byte-source facts. Physical paths are IO facts only and content hashes are output-invalidation facts. Successful module deltas merge transactionally. Diagnosed modules publish no origin association.

URL and metadata selection do not read or hash payloads. `Content`, `Utf8` and `Bytes` read the payload as a semantic input, not for publication. Validate output placement and conflicts before emission-time content metadata checks, hashing or byte reads.

### Exact resource unions

Entry unions include selected entry, reachable source/generated functions, runtime/static fragments, selected builder slot contributions and reachable provider runtime requirements. Preserve authored metadata/use spans for diagnostics.

Package unions include selected exports, resource-bearing exported folded values, reachable implementations and provider runtime requirements allowed by that target. Preserve defaults in a selected type's stored representation, including private fields. Only a receiver exposed through this facade contributes method roots and parameter defaults merely by publication. Storing a type privately does not select another facade's operations. Compute unions from link facts and metadata, without rescanning HIR. Unused private resources contribute nothing.

### Output placement

Default placement preserves a project resource's path relative to the selected project directory, including its marked directory if resource-owned. A resource from a separate source package uses an injective package prefix followed by its package-relative path, regardless of aliasing or re-export. A paired asset selected locally and through its scoped name keeps one module-owned origin and one copy at the same destination. Provider-managed and generated resources use their declared output paths and byte sources. An SDK builder can instead make an [explicit relative output reservation](#builder-slots-and-entry-roots).

One encoder owns package prefixes. Injective means distinct stable package origins/names/instances cannot map to the same prefix. Consumer aliases never change output identity. A future package-instance policy must remain part of that identity rather than relying on display names.

### URL contexts

A URL context is the artefact whose resolution rules observe the string, not necessarily the JavaScript or Wasm file containing its generated code. Page HTML, inline CSS and ordinary page runtime strings use the page document. Standalone CSS uses its stylesheet. Other sinks/builders need explicit policies.

A reachable use without an assignable context is rejected before lowering. URL rendering uses the validated output path, computes a lexical relative path from the context's base directory, uses `/`, percent-encodes UTF-8 segments and prefixes same/descendant paths with `./`. Parent-relative `../` remains valid in output URLs.

The base of an ordinary artefact is its parent. An HTML page starts at its public address instead: the page directory with a trailing slash, or that directory's parent for a slashless page whose index alias redirects. A page below the site root which answers at two depths has no relative base, so its URLs start at the project origin. Companion scripts, import maps and Wasm use the same base.

Functions constructing structural `String` values at runtime may therefore lower differently by entry context. Their normalised URL maps participate in physical variant identity, not canonical HIR, public type identity or source legality. Static fragments use the same placement authority.

URL maps hold unescaped URLs. Each structural occurrence applies its pending `$escape_html` count to the final URL in its own context. This count affects text, not resource identity, output ownership or the number of files published.

### Conflicts and content IO

An origin used by several entries emits once where output placement matches. Equal output path and equal origin deduplicate. Equal output path with different origins fails, even when bytes happen to match, with both useful use locations.

A builder plans one claim per output path. Pages, generated outputs, companions, resources and provider assets share that table with the paths the toolchain keeps for its manifest and development server. Comparison ignores ASCII case, and outputs may share a directory only under one spelling. A claim also fails when one output needs a directory where another writes a file. Glue named by a digest of its own source may be shared by the entries which select it.

A builder can offer the part of this plan which needs no backend choice to `check`. It covers routes, builder slot content, generated outputs and live resources. `build` runs the same plan, then adds the companions and provider outputs of its selected backend. `check` never lowers, renders a document, reads a file for publication or probes an output folder. It still reads the bytes and text which a selection folds. A builder without such a plan keeps the frontend's own guarantees.

Resources participate in the same conflict checks as HTML, CSS, JavaScript, Wasm, manifests and provider outputs. An unchanged provider use and an ordinary resource use deduplicate only when origin and path both agree. Transformed/generated outputs have distinct identity.

All output paths/conflicts validate before content hashing, emission-time metadata checks and byte reads. Diagnostics use semantic origins and authored uses, never reconstructed rendered strings. Read each physical source once per build state and hash reachable bytes once. One read may feed several distinct output records.

### Invalidation

Track targets and ordered pattern membership separately from payload dependencies and live outputs. Adding, removing or renaming a match refreshes membership. An existing directory with no matches is distinct from a missing directory. Unrelated files do not change the selection. Changed bytes behind a URL or metadata have no semantic byte dependency unless another view selects the payload. Refresh live copies and affected provider transforms only. Changes to bytes selected by `Content`, `Utf8` or `Bytes` invalidate the dependent semantic inputs.

Adding, removing or invalidating a resource marker or a co-located root rechecks ownership and per-use access before reusing outcomes. Notify and polling watches retain enough interest to recover from a missing target or an invalid marker without restarting. A watch ignores editor temporary names and links into excluded trees until a build looks one up through a file path. It then observes that entry, but never the excluded tree behind a link. A dev session registers its watch before the first build reads anything, so an edit to a watched input during that build queues a rebuild. A diagnosed rebuild does not write outputs. Successful rebuilds remove obsolete managed copies when no live use requires their destination and leave unmanaged files alone.

Stable-origin changes follow semantic fingerprint rules. Output-route, output-root, origin-policy and URL-context changes replan affected physical/output facts without reopening source legality.

## Output ownership

Artefact builders own output settings/defaults through their config contracts. Non-emitting builders register none. HTML defaults to `_dev` and `_release`, with overrides through the `dev_output` and `release_output` settings.

Output roots are relative to the selected project root. A single-component output name is prefixed once with `_` when needed; a multi-component output path preserves its spelling but requires an underscore-prefixed directory component enclosing the emitted root. Normalize before containment and manifest checks. Reject absolute paths where unauthorized, parent traversal, invalid components, paths resolving to the build root and canonical or lexical source/output overlap that would expose generated content as source. Hidden output roots legitimately live inside the selected source tree. The `_` prefix grants no overwrite or delete rights: the output manifest, owner identity, managed extensions and stale-cleanup policy remain the sole ownership authorities. The build system validates paths/conflicts, skips unchanged writes, maintains manifests and removes stale artefacts. Builders and lowerers return records rather than writing final outputs directly.

Manifest ownership is keyed by stable builder identity and build profile. Development and release cannot silently claim the same root. A conflicting existing owner is diagnosed before writes. One builder never deletes another manifest's files, and normal invocations have no force-overwrite escape hatch.

### Recoverable publication

One writer publishes the whole authorised batch, including unmanaged destinations explicitly supplied by the builder, deferred resources, directory creation, spelling changes, stale retirements and the manifest when enabled. Only a valid matching v4 manifest with compatible managed extensions authorises stale retirement. Missing or recoverable state grants no such rights. Preserve unrelated entries. A tracked file never confers ownership of its parent.

A later build may need a directory where a file stood, or a file where a directory stood. Require exclusive stale authority over the blocking file or every actual file in the blocking subtree. Refuse links, special or protected entries, unknown neighbours, unaccounted empty directories, retained paths and surviving file claims. Also refuse alternate data streams and unrecognised attributes visible to the build user. Administrator-only metadata such as Linux `trusted.*` is outside this contract. Hold the proved files, then the resulting empty directories from the bottom up. Failure to move any blocker aborts the batch. This permits edits between a generated file and page, not simultaneous claims to both shapes. `check` still consults only the current plan.

Validate claims and existing paths before reading live resource bytes. Check write access without truncating replacements. Refuse unsupported locations, file types, metadata or volume boundaries rather than bypassing read-only protection, losing permissions or falling back to copy and delete. Stage selected bytes once in a fresh private directory on the same filesystem outside served output, discovery and watch interest. CLI and SDK write all outputs. Development skips byte-identical files and manifests. A no-op needs no staging directory.

Reserve private directory names, ignoring ASCII case. Unix uses `_moth-publish-` followed by sixteen ASCII letters or digits and `~`. Windows uses `_MP` followed by five ASCII letters or digits and `.PB~` so delayed removal events cannot arrive under a different short name. Neither config aliases nor served snapshots may expose private files, even after an output root change. A matching name never authorises deletion.

The supported hosts are macOS, Linux and Windows with private staging and same-volume rename. Replacement preserves supported user-visible permissions and attributes, not operating-system provenance or privileged audit policy. The writer needs permission to put held entries back and remove newly created entries. On Windows it must be able to read the parent access policy to verify restoration rights independently of backup privileges. Reject unprovable inheritance, including macOS ACLs inheritable by the type of entry being created, Linux creation under SELinux labels, unreadable Linux directory policies, NTFS compression and ReFS integrity or scrub flags. Refuse FUSE replacements and executable OverlayFS replacements. Other OverlayFS replacements need read access and effective write permission for non-mutating inspection. Do not run output files during publication. Permission checks do not detect a running image whose execute bits were subsequently removed.

Hold originals by rename and record each successful live change with its inverse. A failed non-conflicting stale retirement keeps the path in the manifest with a warning. Validate the resulting sorted ownership record and install it last, with the old manifest recoverable. If the manifest is unchanged or disabled, the last required operation commits the batch. Only then discard backups and prune eligible empty parents. Cleanup failure warns without undoing the commit.

On ordinary pre-commit IO failure, reverse completed changes, removing only new entries and restoring originals under their previous spellings. Report the original operational failure and restoration status. If restoration fails, preserve recovery material, identify affected paths and the recovery directory and block further publication to that root in this process pending manual recovery. Visibility during publication is not atomic. This contract does not cover concurrent mutation, exact timestamps, process interruption or power loss. There is no whole-root swap, durable journal or automatic restart recovery.

### Deliberate output pipelines

Output transformations such as minification require an explicit ordered pipeline. A stage consumes its predecessor's manifest, declared inputs and a bounded output contract. The final manifest records the complete pipeline identity. Independent builders cannot simulate composition by overwriting one another.

Exact pipeline syntax remains open design. The ownership requirement applies regardless of its eventual syntax.

## Incremental and persistent artefacts

The compiler defines semantic fingerprint contents. The build system owns invalidation, relinking and compatibility over those facts. A fingerprint is a stable summary used to detect changes, not a second semantic representation.

### In-memory reuse

The first development build compiles the full selected graph. Later builds reuse successful immutable artefacts. A changed module rebuilds. Semantic consumers rebuild only when a provider's public-interface fingerprint changes, including any exported access/effect/lifetime fact. Summary-carried numeric constraint guarantees participate in that interface, so a provider that starts using fast arithmetic or gains a reachable trap invalidates its semantic consumers. There is no separate exported-effect fingerprint.

Entries relink or regenerate when their implementation, dormant-root, runtime-dependency, generated, entry-settings, project-field or relevant backend-config inputs change. A private body change need not recompile semantic consumers. Dormant root changes affect entries that activate that root. Runtime-dependency changes update capabilities, glue and resource planning.

Configuration and exact typed-input dependence use existing fingerprint domains, including private implementation and compatibility. Fingerprints carry the canonical exact numeric type and value wherever those facts affect semantics; there is no numeric-profile dimension. Static Bool selection creates no new fingerprint family and never changes declaration identity. Project-field dependencies remain field-granular. Documentation-only changes update documentation/editor indexes without invalidating semantic consumers or executable variants.

Diagnostic limits are request policy, not semantic reuse identity. Changing them invalidates no successful semantic artefact, and reused successful modules consume no error allowance. A changed module whose current compilation failed or was skipped never reuses an old success, and a failed request emits no partial project output. Diagnostic replay must validate source/dependency identity, policy and coverage separately. A report truncated at one allowance is not complete after the allowance rises. A legitimately replayed diagnostic counts once in the new request.

The cache-reuse validation gate requires evidence that a semantic or physical cache reused an artefact before testing invalidation. Cover private effect/body changes, public contracts, entry outcome changes, generated sidecars and backend/profile/ABI compatibility against that demonstrated reuse. A cold recompilation or a writer's skipped-unchanged result alone cannot satisfy this gate. Rebuild/write/serve tests prove current output freshness separately, including exact entry cause codes and diagnosed exports without treating old successful output as the new result.

### Physical variant invalidation

Changed memory-plan inputs invalidate affected variants without necessarily recompiling modules. Shared topology/requirements may survive replanning. Different plan fingerprints cannot reuse emitted code even when other pre-plan facts match.

URL maps and site-root policies follow the same physical/output separation. Resource bytes follow content invalidation. A provider public-interface change still invalidates semantic consumers independently of these physical changes.

### Persistent compatibility

Persisted modules, packages and generated artefacts preserve the same semantic boundaries. Reuse requires compatible compiler artefact/language versions, stable project/package identity, source/config fingerprints containing their exact typed facts, dependency interface fingerprints, used Core/Builder capabilities, frontend feature selection, relevant ABI/layout policy and generated request identity where applicable.

Grammar changes affect language compatibility. Changes to an exported typed wrapper, constructor default, callback receiving name or default, or exported constant name change the public semantic fingerprint used by consumers.

Changes to field visibility, selected receiver methods and the representation
reachable through private fields participate in interface invalidation.
A builder consuming a Moth-derived MON schema uses the compiler's
[eligibility decision](compiler-design-overview.md#moth-native-integration-boundary).

Custom Type identity and MON schema compatibility include canonical hidden
origins, ordered common and payload fields, defaults, callback contracts and
observable sharing in frozen graphs. Reuse cannot equate separately declared
types or distinct equal allocations by shape. These facts belong to the
existing semantic fingerprints.

Persisted physical variants also require the complete validated physical identity, including memory-plan and applicable URL-map/site-root fingerprints. Process-local IDs and absolute paths are not compatibility keys. Canonical identities and self-contained or remappable lookup data preserve meaning across processes.

Incompatible artefacts are discarded and rebuilt. Normal builds perform no best-effort deserialisation, partial migration or compatibility repair. Exact persistent encoding remains a separate design choice constrained by these rules.
