# Moth codebase index for quick navigation

Flow: [CLI](crates/moth-cli/src/) → [projects](src/projects/) → [build_system](src/build_system/) → [compiler_frontend](src/compiler_frontend/) → tokenizer → headers → module_dependencies → ast → hir → borrow_checker → backends/projects.

## Root

- [moth CLI package](crates/moth-cli/Cargo.toml) and [entry](crates/moth-cli/src/main.rs): owns the `moth` executable and depends on the compiler library and Lappet.
    - [command dispatch](crates/moth-cli/src/cli.rs), [status presentation](crates/moth-cli/src/command_status.rs) and [HTML scaffolding](crates/moth-cli/src/scaffold/).
    - [parser tests](crates/moth-cli/src/tests/cli_tests.rs), [subprocess contracts](crates/moth-cli/tests/cli_exit_status.rs) and [installed-layout contracts](crates/moth-cli/tests/installed_layout.rs) for a relocated executable reading its own `packages/`.
- [crate module surface](src/lib.rs), including the public convenience re-export `moth::mon` for the standalone [moth-mon crate](crates/moth-mon/) (owned values, prepared schemas, literal-only encode/decode)
- [timing facade](src/timing.rs), [typed timing schema](src/timing/enabled/schema.rs), [collector](src/timing/enabled/collector.rs), and [summary](src/timing/enabled/summary.rs): compile-erasing timing/counter entry points, schema-v1 metric ownership, immutable process configuration, command/raw session channels, aggregate snapshots and inactive fast-path policy.
- [Moth source packages](packages/): compiler-shipped package files (source-backed packages and Builder binding assets), read from `packages/` beside an installed executable or from this checkout for source builds; the release archive ships this directory. Every registered source package publishes through a directly contained `@package.moth`.
    - [@core/html Core package](packages/core/html/@package.moth): compile-time HTML markup helper templates (`canvas`, `p`, `h1`-`h6`, `div`, `table`, etc.). Internal helpers live in [packages/core/html/private_helpers.moth](packages/core/html/private_helpers.moth).
    - [@core/css Core package](packages/core/css/@package.moth): compile-time inline style fragments (`center`, `right`, `left`, `smaller`, `medium`, `larger`) that fill `@core/html` `style` slots.
    - [@builder/web/site Builder package](packages/builder/web/site/@package.moth): static structural site-root URL helpers (`root`, `url`). Its [README](packages/builder/web/site/README.md) holds the package boundary.
    - [@builder/web/canvas](packages/builder/web/canvas/), [@builder/web/graphics](packages/builder/web/graphics/) and [@builder/web/page](packages/builder/web/page/) Builder binding assets: `canvas.js` backs the Canvas 2D free functions, `graphics.js` is the WebGL2 package with no public symbols yet, and `page.js` gives live browser document and viewport snapshots plus the opt-in `sync_navigation` helper. Each directory's `README.md` holds the package's living design and plan; the HTML builder emits the shipped file when calls reach it.
    - [Core binding packages](src/builder_surface/core_packages/): compiler-owned operations and prelude visibility policy.
- [VERSION](VERSION) and [release tooling](xtask/src/release.rs): one pinned Moth ObVer identity, prerelease policy and Git tag validation/publication.
- [validate/bench/docs workflow](justfile)
- [contributor workflow and validation commands](CONTRIBUTING.md)
- [Custom Types language route](docs/docs/custom-types/@entry.moth) and [focused reference index](docs/docs/custom-types/overview.mtf): named and anonymous nominal types, common fields, variants, construction, patterns, equality and receiver methods. This replaces the separate Structs and Choices routes.
- [Constant Custom Type values](docs/docs/constants/constant-custom-values.mtf): evaluation, graph-preserving materialisation and exported anonymous constants.
- [Accepted language routing index](docs/developer-docs/language/overview.mtf) and [roadmap](docs/roadmap/roadmap.md): permanent semantic owners and sequenced implementation work.

## Lappet runtime and package infrastructure

- [Lappet crate](crates/lappet/README.md) and [library entry](crates/lappet/src/lib.rs): feature-split workspace library, dependency-free with no feature enabled.
    - [runtime](crates/lappet/src/runtime/mod.rs): the `runtime` feature's Wasmtime mechanics, with no host ABI. Public: the Cranelift [engine](crates/lappet/src/runtime/engine.rs) policy and native optimisation choice, [compiled modules](crates/lappet/src/runtime/module.rs), [instance limits](crates/lappet/src/runtime/limits.rs) and classified [runtime errors](crates/lappet/src/runtime/error.rs). Crate-private: [host import](crates/lappet/src/runtime/imports.rs) registration and preflight, [instances](crates/lappet/src/runtime/instance.rs) with export calls, deadlines and quarantine, the sendable and thread-bound [instance kinds](crates/lappet/src/runtime/kind.rs), [fault classification](crates/lappet/src/runtime/fault.rs), the [staging table](crates/lappet/src/runtime/staging.rs), the [resource table](crates/lappet/src/runtime/resource.rs) with its process-wide token generator and the per-call [context holder and slot](crates/lappet/src/runtime/context.rs). [tests](crates/lappet/src/runtime/tests/) run authored core Wasm fixtures under both optimisation levels.
- [Runtime design](crates/lappet/docs/design.md), [package-manager design](crates/lappet/docs/package-manager.md) and [independent roadmap](crates/lappet/roadmap.md): accepted contracts, milestone order, waits on `main` and isolated-worktree implementation checkpoints.
- Lappet plans: none is active. The Lappet roadmap owns the order and records each delivered milestone.
- [Wasmtime integration reference](crates/lappet/docs/wasmtime-integration.md): the pinned Wasmtime release, the API surface Lappet uses, the findings that changed implementation choices and the excluded features.
- [Host resource and context API](crates/lappet/docs/host-resources.md): accepted Rust API for resource ownership, access, per-call context and the sendable and thread-bound instance kinds.
- [Host ABI adapter responsibilities](crates/lappet/docs/host-abi.md): Lappet's installation, conversion, staging-table and resource-table duties over the compiler-owned [native host ABI](docs/developer-docs/memory-management/native-host-abi/native-host-abi.mtf).
- [Wasm optimisation reference](docs/developer-docs/wasm-optimisation/overview.mtf) and [detailed authority](docs/developer-docs/wasm-optimisation/wasm-optimisation.mtf): shared compiler/native-code policy. Its [page](docs/developer-docs/wasm-optimisation/@entry.moth) composes the site.
- [Lappet introduction](docs/docs/lappet/lappet.mtf) and [page](docs/docs/lappet/@entry.moth): application and embedding overview, with implementation status explicit.

## Standalone lexical, MON and host crates

- [moth-lexical entry](crates/moth-lexical/src/lib.rs): compiler-independent identifier, source-word and numeric leaf facts.
    - [identifier.rs](crates/moth-lexical/src/identifier.rs): Unicode identifier shape and reserved user-name checks.
    - [words.rs](crates/moth-lexical/src/words.rs): shared source-word identities, presentation categories and reservation inventory.
    - [numeric module map](crates/moth-lexical/src/numeric/mod.rs): [grammar.rs](crates/moth-lexical/src/numeric/grammar.rs) spelling and normalisation, [parse.rs](crates/moth-lexical/src/numeric/parse.rs) destination materialisation, [format.rs](crates/moth-lexical/src/numeric/format.rs) precision-aware formatting and [binary16.rs](crates/moth-lexical/src/numeric/binary16.rs) finite F16 conversion.
    - [precision.rs](crates/moth-lexical/src/numeric/precision.rs), [fixed_scalar.rs](crates/moth-lexical/src/numeric/fixed_scalar.rs) and [decimal.rs](crates/moth-lexical/src/numeric/decimal.rs): exact binary precision and fixed scalar identities, plus borrowed Dec scale/text facts. Compiler typing and arbitrary-precision arithmetic stay in `moth`.
- [moth-mon entry](crates/moth-mon/src/lib.rs): standalone literal-data codec and canonical Rust API documentation, depending on `moth-lexical` rather than the compiler.
    - [reader.rs](crates/moth-mon/src/reader.rs), [writer.rs](crates/moth-mon/src/writer.rs): literal decoding and completed encoding for records, contextual variants, bracket sequences and maps.
    - [model.rs](crates/moth-mon/src/model.rs), [schema.rs](crates/moth-mon/src/schema.rs): owned values, prepared common and payload field views, defaults and receiving validation.
    - [numeric.rs](crates/moth-mon/src/numeric.rs), [map_keys.rs](crates/moth-mon/src/map_keys.rs): codec-specific scalar conversion and typed map-key validation.
    - [budget.rs](crates/moth-mon/src/budget.rs), [error.rs](crates/moth-mon/src/error.rs): resource accounting, exact input byte spans and public `MonError` projection.
    - [public API tests](crates/moth-mon/tests/public_api.rs), [numeric cases](crates/moth-mon/tests/public_api/numeric.rs) and [resource cases](crates/moth-mon/tests/public_api/resources.rs): external Rust API coverage. Focused reader, schema and writer tests live in [src/tests/](crates/moth-mon/src/tests/).
- [moth-host entry](crates/moth-host/src/lib.rs): dependency-free host contract vocabulary. The compiler re-exports it as `moth::host`.
    - [descriptor.rs](crates/moth-host/src/descriptor.rs): the closed `HostType`/`HostSignature`/`HostFunction` vocabulary and the Moth type each variant names.
    - [identity.rs](crates/moth-host/src/identity.rs): `HostBindingIdentity`, the canonical package path plus structured symbol path a runtime matches implementations by.
    - [requirements.rs](crates/moth-host/src/requirements.rs): `HostImportRequirement`, `HostExportRequirement` and the canonical, duplicate-free `HostRequirements` list a compiler produces and a runtime consumes.
    - [selection.rs](crates/moth-host/src/selection.rs): the builder's fluent `HostExports` selection, its name rules and the validated `HostExportSelection`.
    - [preflight.rs](crates/moth-host/src/preflight.rs): the pure-Rust comparison of required imports against declared Rust implementations, with typed mismatch reasons.
    - [descriptor tests](crates/moth-host/src/tests/descriptor_tests.rs): the read surface the compiler conversion uses.

## Project/build shell

- [compiler-backed project services](src/projects/): kw — check, build, dev, routing.
    - [build_command.rs](src/projects/build_command.rs): owns build execution, output planning, the CLI report over the shared output-publication sequence and timing around the CLI's completed-outcome presentation.
    - [check.rs](src/projects/check.rs): frontend-only diagnostics.
    - [routing.rs](src/projects/routing.rs): path/origin rules.
    - [settings.rs](src/projects/settings.rs): Config/defaults/known paths and the builder section settings store.
    - [dev_server](src/projects/dev_server/): HTTP/SSE/watch rebuild loop, injected dev client and bounded runtime entry-error reports kept separate from build state. kw: serve, hot reload, runtime report.
        - [runtime_report_tests.rs](src/projects/dev_server/tests/runtime_report_tests.rs), [dev_client_tests.rs](src/projects/dev_server/tests/dev_client_tests.rs): socket-level runtime-report validation and served dev-client observable behaviour.
    - [html_project](src/projects/html_project/): HTML builder and HTML-Wasm integration. kw: shell, assets, wasm.
- [builder boundary above frontend](src/build_system/): kw — config, modules, artifacts, cleanup.
    - [build.rs](src/build_system/build.rs): build_project, BuildResult, success-only `ProjectCompilation` over retained graph boundaries, entry/linked-module assembly, compiler/backend orchestration and the shared output-publication sequence. Compiler module artefact lanes live in [module_compilation](src/compiler_frontend/module_compilation/).
    - [project_config.rs](src/build_system/project_config.rs) + [project_config/](src/build_system/project_config/): locates and reads `@config.moth`, calls the compiler's [config compilation service](src/compiler_frontend/single_source_compilation/config.rs), then validates and applies folded values to `Config` before finalizing its retained source spans.
    - [package_libraries.rs](src/build_system/package_libraries.rs) and [package_selection.rs](src/build_system/package_selection.rs): validate project library roots and exclusion facts, then resolve the declared exact ObVer source-build closure before Stage 0 indexing.
    - [path_validation.rs](src/build_system/path_validation.rs): project path policy checks.
    - [utils.rs](src/build_system/utils.rs): shared builder helpers.
    - [create_project_modules](src/build_system/create_project_modules/): Stage 0 module/source discovery.
        - [file_reference_resolution.rs](src/build_system/create_project_modules/file_reference_resolution.rs), [resource_inputs.rs](src/build_system/create_project_modules/resource_inputs.rs): shared directory/synthetic physical resolution for graph-active file-value paths, deterministic settled-target caching, byte-free resource source identity and missing-target watch interests.
        - [module_preparation.rs](src/build_system/create_project_modules/module_preparation.rs): per-module preparation scheduling, serial/per-file/chunked parallel policy, module error-allowance truncation and deterministic string-table merging. Stops at prepared syntax.
        - [generated_store.rs](src/build_system/create_project_modules/generated_store.rs): boundary-local storage of completed generated records, duplicate prevention and transactional publication of one module's delta.
        - [module_inventory.rs](src/build_system/create_project_modules/module_inventory.rs), [source_discovery.rs](src/build_system/create_project_modules/source_discovery.rs), [source_preparation.rs](src/build_system/create_project_modules/source_preparation.rs), [prepared_source.rs](src/build_system/create_project_modules/prepared_source.rs), [prepared_module.rs](src/build_system/create_project_modules/prepared_module.rs): direct owned-`SourceId` loading, synthetic traversal with final-domain success/diagnosed publication, retained one-pass source preparation and source-kind handoff, and the Stage 0 record pairing compiler-owned prepared input with build-owned scheduling facts.
        - [source_package_discovery.rs](src/build_system/create_project_modules/source_package_discovery.rs), [module_artifact_store.rs](src/build_system/create_project_modules/module_artifact_store.rs), [compiled_boundary.rs](src/build_system/create_project_modules/compiled_boundary.rs): source-package registration and the project-name/project-local package prefix collision check, one independent boundary index per selected package, dense module artefact store with per-module outcome slots, the shared completed-package materialisation index that later boundaries borrow, command-owned project diagnostic budget and scheduling-cutoff proof, incomplete-graph validation that accepts unvisited slots only under a recorded cutoff, and retained project/source-package graph boundaries for the frontend outcome.
        - [source_tree_index.rs](src/build_system/create_project_modules/source_tree_index.rs), [module_identity.rs](src/build_system/create_project_modules/module_identity.rs), [module_namespace/mod.rs](src/build_system/create_project_modules/module_namespace/mod.rs), [route_publication.rs](src/build_system/create_project_modules/module_namespace/route_publication.rs), [project_module_graph.rs](src/build_system/create_project_modules/project_module_graph.rs): one canonical source traversal, a dense `SourceRecordIndex` inventory with stable logical ordering, closed semantic/provider classification and indexed directory-provider lookup, boundary-aware namespace resolution with one child owner for public-route publication and collision failures, project module graph with dependency edges by local IDs, deterministic module assignment, structural ancestry, scoped support visibility and construction adjacency frozen into deterministic compile waves.
        - [facade_route_prepass.rs](src/build_system/create_project_modules/facade_route_prepass.rs): one Stage 0 facade preparation pass per project or registered source-package boundary, owned public-route claims and the boundary-local preparation/origin caches the module walk adopts.
        - [source_loading.rs](src/build_system/create_project_modules/source_loading.rs), [compilation.rs](src/build_system/create_project_modules/compilation.rs): source load, shared directory/synthetic package discovery and publication, readiness waves, per-boundary facade route prepublication, one compiler module compilation call per ready module and atomic publication of what it returns.
        - [project_structure_diagnostics.rs](src/build_system/create_project_modules/project_structure_diagnostics.rs): structured layout, root and name-conflict diagnostics; project and package collision discovery lives in `source_tree_index.rs`.
        - [project_roots.rs](src/build_system/create_project_modules/project_roots.rs): project/entry roots.
        - [source_discovery_error.rs](src/build_system/create_project_modules/source_discovery_error.rs): diagnostic boundary.
    - [output](src/build_system/output/): validated output plans, portable path policy, prepared artifact writing, write orchestration, stale manifest cleanup and the output-root fields every builder section registers.
- [builder SDK](src/builder/): public `moth::builder` definitions and build driver for custom Rust builders. `BuilderDefinition` registers source packages, native host packages, optional source kinds and the builder's configuration section through the builder surface and validates them in one `finish`.
    - [definition.rs](src/builder/definition.rs): the public definition draft and the registered builder surface.
    - [config_section.rs](src/builder/config_section.rs): the builder-owned configuration section description with string and bool setting descriptions, required and default rules and the shared output-root fields.
    - [project.rs](src/builder/project.rs): the public `ProjectBuilder` trait, the `build_project` driver over the shared build orchestration and `BuiltProject::write_outputs` over the shared output-publication sequence.
    - [compiled_project.rs](src/builder/compiled_project.rs): the compiled project handle with its typed builder-settings view, the owner-bound package facade handle, the build context with the native Wasm request and its opaque module result, and the validated artefact set.
    - [error.rs](src/builder/error.rs): the public error kinds and the rendered compiler messages.
- [host conversion](src/builder/host_conversion.rs): one leaf table maps the `moth-host` descriptor, external-package ABI and canonical public type spellings in both directions, so registration and requirement production cannot drift. The vocabulary itself lives in [moth-host](crates/moth-host/src/lib.rs).
- [host requirements](src/builder/host_requirements.rs): the compiler-owned production of import and export requirements for a project package assembly. The selected facade exports are the artefact's executable roots, so it walks reachability from them through the assembly's one cross-module walk and resolves each reached module's own registry.
- [builder SDK fixture crate](crates/moth-builder-fixture/src/lib.rs): external-crate consumer of `moth::builder` and `moth::host` only. Its [workflow test](crates/moth-builder-fixture/tests/whole_workflow.rs) registers a source package, manual host descriptors and a configuration section, compiles the facade-only [project fixture](crates/moth-builder-fixture/moth/project/@package.moth), publishes one artefact and observes the native-Wasm capability error.
- [builder surface](src/builder_surface/): core packages, external import providers and package metadata.
    - [package_metadata.rs](src/builder_surface/package_metadata.rs): the origin and backing axes, including the `HostBinding` backing that marks an SDK host package a native runtime implements.
    - [definition.rs](src/builder_surface/definition.rs): the common surface, including root destination registration, the mandatory `@core/html` and `@core/css` Core/MothSource roots and the one compiler-shipped package directory resolution.
    - [config_schema.rs](src/builder_surface/config_schema.rs): the flat catalogue of compiler and builder settings, with their types, defaults, permissions and name collisions.
    - [source_file_kind_registry.rs](src/builder_surface/source_file_kind_registry.rs): compiler-owned `.moth`/`.mtf` classification plus optional builder registrations such as plain Markdown.
    - [core_packages/](src/builder_surface/core_packages/): prelude, io, math, collections, text, random and time.
    - [external_import_providers/](src/builder_surface/external_import_providers/): provider registry and resolution table.

## Frontend stage map

- [frontend module map](src/compiler_frontend/mod.rs); [CompilerFrontend stage facade](src/compiler_frontend/pipeline.rs) — held by the services below, not an entry point of its own; its semantic stage methods are frontend-private
- [module_compilation](src/compiler_frontend/module_compilation/): compiler-owned module compilation boundary — [service.rs](src/compiler_frontend/module_compilation/service.rs) `compile_module`, the canonical local semantic sequence, [context.rs](src/compiler_frontend/module_compilation/context.rs) the provider interfaces and options one job reads, [options.rs](src/compiler_frontend/module_compilation/options.rs) frontend options, [prepared.rs](src/compiler_frontend/module_compilation/prepared.rs) provider-independent prepared input, [artefact.rs](src/compiler_frontend/module_compilation/artefact.rs) `Module` executable/link-fact/compiler-metadata lanes and `CompiledModuleArtifact`, [generated/](src/compiler_frontend/module_compilation/generated/) request canonicalisation, materialisation, convergence, sidecars and the per-transaction generated delta, [outcome.rs](src/compiler_frontend/module_compilation/outcome.rs) success/diagnosed classification, [external_imports.rs](src/compiler_frontend/module_compilation/external_imports.rs) provider and builder runtime import candidates, [stages.rs](src/compiler_frontend/module_compilation/stages.rs) warning-preserving HIR and borrow wrappers. kw: FrontendOptions, PreparedModuleInput, ModuleSemanticResult.
    - [generated/requests.rs](src/compiler_frontend/module_compilation/generated/requests.rs): canonical generated-request type and evidence identities, including on-demand builtin cast proofs from the frozen requester.
    - [generated/never_proofs.rs](src/compiler_frontend/module_compilation/generated/never_proofs.rs): requester-side Never proof union that rejects proof cycles closing through generated instances.
    - [generated/failure_validation.rs](src/compiler_frontend/module_compilation/generated/failure_validation.rs): exact failure-summary queries for authored obligations in discarded static branches. Detached generated bodies contribute validation facts before private failure lanes are installed.
- [single_source_compilation](src/compiler_frontend/single_source_compilation/): the two named short compiler paths that stop at folded AST — [config.rs](src/compiler_frontend/single_source_compilation/config.rs) the `@config.moth` stage sequence, dialect surface and live source-span outcome, [moth_template.rs](src/compiler_frontend/single_source_compilation/moth_template.rs) the direct `.mtf` fold and source-span finalization boundary. kw: compile_config_source, ConfigCompilationOutcome, compile_moth_template_source, InvalidConfigReason.
- [source](src/compiler_frontend/source/): build-lifetime source registration, database-owned logical path identities, loaded snapshots, exact compact spans and lazy line indexes. kw: SourceDatabase, SourceId, SourceSlot, SourceRecord, LocalSpan, SourceSpan.
- [tokenizer](src/compiler_frontend/tokenizer/): lex source and templates into immutable source-owned `SourceTokens`, with compact `TokenShape` records and exact `LocalSpan` ranges. kw: TokenizeMode, SourceTokens, TokenShape, LocalSpan, TokenRange.
- [headers](src/compiler_frontend/headers/): retained dependency/declaration shells, dependency-clause syntax, local ordering hints, interface binding, start-body split and ModuleSymbols. kw: dependency_clause_syntax, dependency_target, facade, visibility.
    - [binding_environment](src/compiler_frontend/headers/binding_environment/): header-owned file visibility, dependency binding, namespace records and provider-interface projection.
    - [dependency_paths.rs](src/compiler_frontend/headers/dependency_paths.rs): authored dependency-path validation before retained-clause registration.
    - [dependency_target.rs](src/compiler_frontend/headers/dependency_target.rs): source-versus-provider classification and checked provider-target decoding.
    - [start_capture.rs](src/compiler_frontend/headers/start_capture.rs): implicit entry-start body capture; source-owned token ranges for non-header top-level tokens and runtime templates.
- [declaration_syntax](src/compiler_frontend/declaration_syntax/): shared declaration/type shell parsers. [custom_type.rs](src/compiler_frontend/declaration_syntax/custom_type.rs) retains common fields, variants, inline children and default ranges.
- [module_dependencies.rs](src/compiler_frontend/module_dependencies.rs): topological header ordering. kw: dependency edges, cycles.
- [compiler_messages](src/compiler_frontend/compiler_messages/): typed user-facing diagnostic reports, structured compiler-bug reports and infrastructure failure transport. User-caused input errors return `Diagnosed`; operational failures return ordered `InfrastructureErrors`; only proven invariant violations panic through `compiler_bug!`.
    - [compiler_bug.rs](src/compiler_frontend/compiler_messages/compiler_bug.rs): compiler stage, resolved bug payload, formatter and host panic hook.
    - [diagnostic_bag.rs](src/compiler_frontend/compiler_messages/diagnostic_bag.rs): stage-local draft accumulation; [prepared_batch.rs](src/compiler_frontend/compiler_messages/prepared_batch.rs): owning-boundary capture of type-display facts and identity owners.
    - [discovery_stops.rs](src/compiler_frontend/compiler_messages/discovery_stops.rs): copyable one-byte diagnostic-discovery stop metadata for the module error allowance, AST recovery work guard and project scheduling cutoff, plus the shared truthful stop line. Its [tests](src/compiler_frontend/compiler_messages/tests/discovery_stops_tests.rs) cover flag merging and presentation.
    - [diagnostics](src/compiler_frontend/compiler_messages/diagnostics/): typed family schema and constructors, compact records and side stores, report freezing and read-only `DiagnosticView`s. Foreign-site context references are report-owned and indexed by `ForeignSiteRecord`.
    - [compiler_errors.rs](src/compiler_frontend/compiler_messages/compiler_errors.rs): public `CompilationResult`/`CompilationOutcome` separate success warnings, diagnosed reports, and aggregated infrastructure errors; compiler bugs panic.
    - [diagnostic_types](src/compiler_frontend/compiler_messages/diagnostic_types/): `TypeDisplaySnapshot` records and builder used for frozen diagnostic rendering without retaining live type environments.
- [symbols](src/compiler_frontend/symbols/): StringId, PathId, compiler symbols and compiler-local naming diagnostics over shared lexical policy.
  - [path_interner](src/compiler_frontend/symbols/path_interner/): four-byte `PathId` handles into one parent-linked table, embedded in the source database during registration and borrowed for lookup.
- [paths](src/compiler_frontend/paths/): source-owned authored path syntax, path normalization, formatting and resolution. kw: PathSyntaxTable, dependency paths, source roots.
  - [file_references.rs](src/compiler_frontend/paths/file_references.rs): prepared non-dependency path classification and the keyed, remappable Stage 0 resolved-reference handoff consumed by module semantics.
  - [resource_identity.rs](src/compiler_frontend/paths/resource_identity.rs): portable owner-relative resource paths and stable module/provider resource origins. kw: StableResourceOriginId, PortableResourcePath.
  - [module_resources.rs](src/compiler_frontend/paths/module_resources.rs): module-local dense resource origin table. kw: ResourceId, ModuleResourceOrigin.
- [source_packages](src/compiler_frontend/source_packages/): package-root registration and public dependency boundaries.
- [semantic_identity.rs](src/compiler_frontend/semantic_identity.rs): stable package, module, declaration, trait, evidence and callable origin identities plus `ExportBinding`.
- [canonical_type_identity.rs](src/compiler_frontend/canonical_type_identity.rs): owned cross-module identities and fallible `TypeId` projection for builtin, source nominal, binding-backed opaque, constructed and exported generic-parameter type shapes.
- [public_interface/](src/compiler_frontend/public_interface/): declaration-centric direct-interface model, export/type/receiver/trait/evidence projection and post-borrow local finalization. kw: `DirectExportSeed`, `CallableSeed`, `PublicInterfaceDraft`, `LocalPublicInterface`.
- [execution_constraints.rs](src/compiler_frontend/execution_constraints.rs): the exact execution constraint names, the spans where a head, statement or trait writes them, the obligations a verified boundary owes and the spanless set in public contracts.
- [folded_value.rs](src/compiler_frontend/folded_value.rs): one owned backend-neutral folded-value vocabulary and converter shared by exported constants and retained defaults.
- [folded_template.rs](src/compiler_frontend/folded_template.rs): one constant template pattern generic over its leaf domain. Donors store local leaves and the public interface carries owned leaves. kw: `ConstTemplatePattern`, `LocalLeaves`, `PublicLeaves`, `TemplateOutput`, `SlotReceiver`.
- [builder_root_slots.rs](src/compiler_frontend/builder_root_slots.rs): builder-registered root destinations with their types and supply modes, and the folded contribution handoff.
- [module_metadata.rs](src/compiler_frontend/module_metadata.rs): named HIR-lowering result, resolved documentation metadata, structural resource handoff and non-HIR metadata validation.
- [external_packages](src/compiler_frontend/external_packages/): virtual package registry, external IDs. kw: @core, @builder, opaque.
- [builtins](src/compiler_frontend/builtins/): compiler-owned types/ops/casts/runtime error metadata.
    - [member_rules.rs](src/compiler_frontend/builtins/member_rules.rs): shared allocation-free collection/map argument, success-slot and fallibility rules for AST construction and HIR validation.
- [style_directives](src/compiler_frontend/style_directives/): frontend-owned template and source directive registry, operand capture, statement constraints, region labels and runtime fragment attachment.
- [datatypes](src/compiler_frontend/datatypes/): TypeEnvironment/TypeId semantic identity; authored type syntax lives in [parsed.rs](src/compiler_frontend/datatypes/parsed.rs).
    - [callable_returns.rs](src/compiler_frontend/datatypes/callable_returns.rs): `Returns | Never` callable return contract shared by AST signatures, function types, trait requirements and HIR. Ordinary `Returns` keeps allocation-free zero/one success slots plus the independent error channel. `Never` is a whole contract, not a `TypeId` or empty slot list.
    - [number.rs](src/compiler_frontend/datatypes/number.rs): immutable `NumberValue` Dec coefficients, exact receiving materialisation, arbitrary-precision arithmetic and integer/rescale conversion. Shared scale and allocation-free decimal text facts live in `moth-lexical`.
    - [numeric_power.rs](src/compiler_frontend/datatypes/numeric_power.rs): portable binary64 power for constant folding.
- [type_coercion](src/compiler_frontend/type_coercion/): compatibility/contextual/string coercion.
- [value_mode.rs](src/compiler_frontend/value_mode.rs): access modes (frontend root, shared by coercion and lowering).
- [traits](src/compiler_frontend/traits/): trait definitions, evidence, syntax helpers.
- [numeric_text](src/compiler_frontend/numeric_text/): compiler-owned numeric token storage and `StringTable` materialisation adapters over `moth-lexical`.
- [plain_markdown.rs](src/compiler_frontend/plain_markdown.rs): plain-markdown source handling outside template pipeline.
- [syntax_errors](src/compiler_frontend/syntax_errors/): shared syntax error construction.
- [utilities](src/compiler_frontend/utilities/): small frontend-local helpers; [portable_path_display.rs](src/compiler_frontend/utilities/portable_path_display.rs) is the sole host-path display formatter.
- [keywords.rs](src/compiler_frontend/keywords.rs): compiler `TokenTag` mapping over the shared `moth-lexical` source-word inventory.
- [arena](src/compiler_frontend/arena/): AST/HIR allocation arenas and capacity budgeting.
- [instrumentation](src/compiler_frontend/instrumentation/): compile-time counters and frontend stats.
- [const_eval](src/compiler_frontend/ast/const_eval/): AST-stage conservative constant folding over the phase-owned `ExprId` expression DAG, leaving the original root in place when a fold is refused.

## AST stage

- [Stage 4 entry](src/compiler_frontend/ast/mod.rs): env build → emission → finalization.
- [numeric_construction.rs](src/compiler_frontend/ast/numeric_construction.rs): body-local numeric origins, retained value recipes, exact/partial reference views and ordered completion continuations.
- [numeric_known_shape.rs](src/compiler_frontend/ast/numeric_known_shape.rs): known envelopes, numeric leaf relations, no-default exact projection and canonical materialisation.
- [generic_functions/numeric_origins.rs](src/compiler_frontend/ast/generic_functions/numeric_origins.rs): signature-only numeric argument/result links, delayed bounds and concrete request preparation.
- [module_ast orchestration](src/compiler_frontend/ast/module_ast/)
    - [environment](src/compiler_frontend/ast/module_ast/environment/): declarations, aliases, nominal types, signatures, constants.
        - [const_declaration_schedule.rs](src/compiler_frontend/ast/module_ast/environment/const_declaration_schedule.rs) orders constant publication and const body preparation using resolved callable dependencies.
        - [import projection](src/compiler_frontend/ast/module_ast/environment/builder/import_projection/): reachability-driven provider nominals, folded values, callables, and durable canonical interning.
    - [emission](src/compiler_frontend/ast/module_ast/emission/): function/start/body emission, with ordinary concrete-body diagnostic recovery bounded by the module error allowance and the compiler-owned AST work-token guard.
    - [finalization](src/compiler_frontend/ast/module_ast/finalization/): normalize constants/templates and validate types.
        - [expression census](src/compiler_frontend/ast/module_ast/finalization/expression_census.rs): counter-feature-only published AST occurrence, payload and predecessor-layout observations.
        - [authored failure validation](src/compiler_frontend/ast/authored_failure_validation.rs): projects typed branches and their failure dependencies before static selection discards executable work.
    - [scope_context](src/compiler_frontend/ast/module_ast/scope_context/): visibility, local declarations and diagnostic sinks, including checked parameter-frame publication and shared loop/capture binding validation.
        - [lookup.rs](src/compiler_frontend/ast/module_ast/scope_context/lookup.rs): visible declaration lookup, shared new-binding collision checks for bound external symbols and namespaces and reserved-receiver resolution for expressions, statements and place roots.
- [type_resolution](src/compiler_frontend/ast/type_resolution/): parsed type syntax → TypeId.
    - [context.rs](src/compiler_frontend/ast/type_resolution/context.rs): state.
    - [resolve_type.rs](src/compiler_frontend/ast/type_resolution/resolve_type.rs): direct authored-syntax → TypeId orchestration.
    - [lookup.rs](src/compiler_frontend/ast/type_resolution/lookup.rs): names/namespaces/trait-name rejection.
    - [aliases.rs](src/compiler_frontend/ast/type_resolution/aliases.rs): completed alias lookup and use-site projection.
    - [collections.rs](src/compiler_frontend/ast/type_resolution/collections.rs): fixed capacity.
    - [maps.rs](src/compiler_frontend/ast/type_resolution/maps.rs): map key/nesting.
    - [generics.rs](src/compiler_frontend/ast/type_resolution/generics.rs): nominal instances.
    - [signatures.rs](src/compiler_frontend/ast/type_resolution/signatures.rs), [struct_fields.rs](src/compiler_frontend/ast/type_resolution/struct_fields.rs), [type_resolution.rs](src/compiler_frontend/ast/module_ast/environment/type_resolution.rs) (Custom Type member completion and defaults), [recursive_types.rs](src/compiler_frontend/ast/type_resolution/recursive_types.rs).
- [expressions](src/compiler_frontend/ast/expressions/): parsing/type checking/calls/constructors/mutation/options/namespaces. Shared call syntax and retained parameter-slot routing live in [call_arguments.rs](src/compiler_frontend/ast/expressions/call_arguments.rs), call metadata in [call_argument.rs](src/compiler_frontend/ast/expressions/call_argument.rs) and final type/access policy in [call_validation.rs](src/compiler_frontend/ast/expressions/call_validation.rs). [failure_classification.rs](src/compiler_frontend/ast/expressions/failure_classification.rs) owns general failure classification across AST, TIR and runtime handoffs. [assertion_message_effects.rs](src/compiler_frontend/ast/expressions/assertion_message_effects.rs) owns assertion-message escape policy and diagnostics.
    - [closures.rs](src/compiler_frontend/ast/expressions/closures.rs): parses closure literals against their callback parameter and emits each body as a private function.
    - [failure_facts.rs](src/compiler_frontend/ast/expressions/failure_facts.rs): origin-owned failure witnesses and compact expression compatibility summaries.
    - [custom_type_constructor.rs](src/compiler_frontend/ast/expressions/custom_type_constructor.rs): routes common and selected payload slots for named and contextual construction.
    - [generic_nominal_retention.rs](src/compiler_frontend/ast/expressions/generic_nominal_retention.rs): retains numeric-dependent Custom Type arguments, resolves canonical instance edges into the existing constructor seed and completes through the shared ordinary finishers.
    - [generic_nominal_inference.rs](src/compiler_frontend/ast/expressions/generic_nominal_inference.rs): shared constructor bindings, immediate receiving context and final concrete argument inference.
    - [function_calls.rs](src/compiler_frontend/ast/expressions/function_calls.rs): resolves external success types and records the neutral raw-float validation fact from signature/lowering metadata; [external_call_float_selection_tests.rs](src/compiler_frontend/ast/expressions/tests/external_call_float_selection_tests.rs) covers raw and self-validating boundary policy.
    - [parse_expression_places.rs](src/compiler_frontend/ast/expressions/parse_expression_places.rs): named and reserved receiver roots for mutable calls and explicit copies, with postfix and access rules delegated to field access.
    - [expression_store.rs](src/compiler_frontend/ast/expressions/expression_store.rs): phase-owned semantic expression rows addressed by compact `ExprId`, with token-checked construction handles, fixed edges inline and variable payloads in typed side owners.
    - [expression_store_view.rs](src/compiler_frontend/ast/expressions/expression_store_view.rs): borrowed argument, constructor-field and expression views over store rows.
    - [expression_store_snapshot.rs](src/compiler_frontend/ast/expressions/expression_store_snapshot.rs): owned completed-input snapshots, requested only after a rewrite discovers changed edges.
    - [expression_scratch.rs](src/compiler_frontend/ast/expressions/expression_scratch.rs): producer-local candidate DAGs, where nothing borrowed from a candidate survives promotion.
    - [expression_scratch_operations.rs](src/compiler_frontend/ast/expressions/expression_scratch_operations.rs): completed-operation edge visiting and mapping, installation into the builder and side-buffer capacity checks.
    - [expression_rewrite.rs](src/compiler_frontend/ast/expressions/expression_rewrite.rs): immutable rewrites that reuse unchanged rows and promote scratch only for changed roots.
    - [expression_freeze.rs](src/compiler_frontend/ast/expressions/expression_freeze.rs): consuming last-reader remapping from surviving completed roots into exact typed owners.
- [field_access](src/compiler_frontend/ast/field_access/): fields, receiver calls, collection/map builtins.
    - [parse_chain.rs](src/compiler_frontend/ast/field_access/parse_chain.rs): resolved reference uses and storage rejection for open wrappers and named inserts.
- [statements](src/compiler_frontend/ast/statements/): bodies, declarations, returns, loops, matches, catch, value production, Never calls.
    - [body_symbol.rs](src/compiler_frontend/ast/statements/body_symbol.rs): declaration/update routing, explicit whole-place write prefixes and existing-place assignment diagnostics.
    - [fallible_handling/catch_handler.rs](src/compiler_frontend/ast/statements/fallible_handling/catch_handler.rs): shared `catch { ... }` and `catch |err| { ... }` handler parsing with `then` value-production bodies.
    - [branching.rs](src/compiler_frontend/ast/statements/branching.rs): binary, ordered and subject decisions with shared braced arm boundaries.
    - [match_patterns](src/compiler_frontend/ast/statements/match_patterns/), [match_headers.rs](src/compiler_frontend/ast/statements/match_headers.rs) and [match_exhaustiveness.rs](src/compiler_frontend/ast/statements/match_exhaustiveness.rs): named selectors, guard and body access, pending captures and unguarded coverage.
    - [channels.rs](src/compiler_frontend/ast/statements/channels.rs): readiness offers, lexical receive bindings and the channel capability diagnostic.
    - [control_flow_exits.rs](src/compiler_frontend/ast/statements/control_flow_exits.rs): AST-owned exit analysis for fall-through, value production, caller return, divergence and loop-local exits.
    - [terminality.rs](src/compiler_frontend/ast/statements/terminality.rs): function terminality policy, declared-Never and unannotated-divergence body validation, and the shared Never proof-cycle check used by module and generated-instance proofs.
    - [never_call.rs](src/compiler_frontend/ast/statements/never_call.rs): standalone-only Never call placement.
- [Value brackets](src/compiler_frontend/utilities/token_scan.rs): classifies a bracket head at its own depth. [Expression dispatch](src/compiler_frontend/ast/expressions/parse_expression_dispatch.rs) routes ordinary lists and maps to [collections.rs](src/compiler_frontend/ast/statements/collections.rs) and structural forms to the template parser. The [template body parser](src/compiler_frontend/ast/templates/template_body_parser.rs) uses the same bracket classification to route one-expression children and structural children.
- [directive_wait.rs](src/compiler_frontend/ast/directive_wait.rs): parser frames retained while the declaration scheduler completes callees for typed slot defaults.
- [templates](src/compiler_frontend/ast/templates/): template parse/compose/fold/format/render plans/slots/control flow.
    - [template_head_parser](src/compiler_frontend/ast/templates/template_head_parser/): directives, expression heads, suffix control flow.
    - [template_control_flow](src/compiler_frontend/ast/templates/template_control_flow/): const eval/folding/validation/remap.
    - [template_slots](src/compiler_frontend/ast/templates/template_slots/): runtime slot source and site plans, with their TIR materialisation.
    - [styles](src/compiler_frontend/ast/templates/styles/): compiler-owned formatters (markdown, raw, whitespace, `$html`, `$css`, `$escape_html`, `$code`).
        - [code.rs](src/compiler_frontend/ast/templates/styles/code.rs): the `$code` scanner shell, role vocabulary and span emission, with [moth_scanner.rs](src/compiler_frontend/ast/templates/styles/moth_scanner.rs) owning the Moth contextual state machines and [language_profiles.rs](src/compiler_frontend/ast/templates/styles/language_profiles.rs) the profile registry and non-Moth word tables.
    - [template_types.rs](src/compiler_frontend/ast/templates/template.rs), [template_folding.rs](src/compiler_frontend/ast/templates/template_folding.rs).
    - [template_render_units.rs](src/compiler_frontend/ast/templates/template_render_units.rs), [template_renderability.rs](src/compiler_frontend/ast/templates/template_renderability.rs).
    - [create_template_node.rs](src/compiler_frontend/ast/templates/create_template_node.rs): coordinates template intake, completion and publication. [top_level_templates.rs](src/compiler_frontend/ast/templates/top_level_templates.rs) collects entry fragments. [error.rs](src/compiler_frontend/ast/templates/error.rs) defines stage-local failures.
    - [Ordered construction tests](src/compiler_frontend/ast/templates/tests/ordered_construction/): AST value, inference, declaration, call selection, replay, slot loops, capacity, spread and diagnostic contracts.
    - [runtime_handoff.rs](src/compiler_frontend/ast/templates/runtime_handoff.rs): neutral owned AST-to-HIR template handoff vocabulary, with one selector/body conditional and canonical structural walkers.
    - [tir](src/compiler_frontend/ast/templates/tir/): Template IR — AST-local authoritative template representation. kw: TemplateIrStore.
        - [store.rs](src/compiler_frontend/ast/templates/tir/store.rs), [store/control_flow.rs](src/compiler_frontend/ast/templates/tir/store/control_flow.rs), [store/slot_plans.rs](src/compiler_frontend/ast/templates/tir/store/slot_plans.rs), [store/overlays.rs](src/compiler_frontend/ast/templates/tir/store/overlays.rs), [ids.rs](src/compiler_frontend/ast/templates/tir/ids.rs), [node.rs](src/compiler_frontend/ast/templates/tir/node.rs), [summary.rs](src/compiler_frontend/ast/templates/tir/summary.rs): central owned storage, direct conditional and loop nodes, checked mutation and shape metadata.
        - [construction_context.rs](src/compiler_frontend/ast/templates/tir/construction_context.rs): authored positions and contribution evidence. [construction_output.rs](src/compiler_frontend/ast/templates/tir/construction_output.rs) locates early receiving evidence and defines completed output contracts.
        - [root_destinations.rs](src/compiler_frontend/ast/templates/tir/root_destinations.rs): entry and config destination checks for direct named inserts.
        - [numeric_intake.rs](src/compiler_frontend/ast/templates/tir/numeric_intake.rs), [numeric_body_completion.rs](src/compiler_frontend/ast/statements/numeric_body_completion.rs): retained template recipes and body-root completion.
        - [refs.rs](src/compiler_frontend/ast/templates/tir/refs.rs), [view.rs](src/compiler_frontend/ast/templates/tir/view.rs): durable module-local references plus exact view identity, effective reads and structural transitions.
        - [expression_sites.rs](src/compiler_frontend/ast/templates/tir/expression_sites.rs): exact-view and nested expression-payload traversal.
        - [expression_overlays.rs](src/compiler_frontend/ast/templates/tir/expression_overlays.rs): structural/effective expression-overlay collection and precedence.
        - [expression_constness.rs](src/compiler_frontend/ast/templates/tir/expression_constness.rs): shared expression constness and narrow structural queries.
        - [public_const_rebuild.rs](src/compiler_frontend/ast/templates/tir/public_const_rebuild.rs): rebuilds imported const-template projections into the importing module's TIR at reference time, so composition and slot routing still see a template.
        - [preparation.rs](src/compiler_frontend/ast/templates/tir/preparation.rs): exact-view semantic preparation for completed values, runtime rendering and structural helpers.
        - [capacity_proof.rs](src/compiler_frontend/ast/templates/tir/capacity_proof.rs): fixed result bounds from composed contribution occurrences.
        - [fold/](src/compiler_frontend/ast/templates/tir/fold/), [formatter_view.rs](src/compiler_frontend/ast/templates/tir/formatter_view.rs), [render_unit.rs](src/compiler_frontend/ast/templates/tir/render_unit.rs): TIR-native fold reducer, control-flow/wrapper owners, output estimates, format and render-unit preparation.
        - [slot_layout.rs](src/compiler_frontend/ast/templates/tir/slot_layout.rs), [slot_plan.rs](src/compiler_frontend/ast/templates/tir/slot_plan.rs) and [slot_composition/](src/compiler_frontend/ast/templates/tir/slot_composition/): slot schemas, ordered routing and replay. [head_receiver.rs](src/compiler_frontend/ast/templates/tir/slot_composition/head_receiver.rs) applies the selected receiver.
        - [handoff_materialization.rs](src/compiler_frontend/ast/templates/tir/handoff_materialization.rs): owned runtime-template trees for HIR lowering.
- [generic_functions](src/compiler_frontend/ast/generic_functions/): generic templates, calls, inference, instances, diagnostics.
    - [receiver_method_instantiation.rs](src/compiler_frontend/ast/generic_functions/receiver_method_instantiation.rs): shared generic receiver-call and cast-evidence instance inference, bound validation and materialisation requests.
    - [materialisation.rs](src/compiler_frontend/ast/generic_functions/materialisation.rs): declaring-module capture parent, owning only the lane map. Lanes: [stable_types.rs](src/compiler_frontend/ast/generic_functions/materialisation/stable_types.rs) donor-independent capture contracts, [visibility.rs](src/compiler_frontend/ast/generic_functions/materialisation/visibility.rs) stable visibility/namespace capture, [preparation_freeze.rs](src/compiler_frontend/ast/generic_functions/materialisation/preparation_freeze.rs) preparation capture and publication freeze, including exact-origin concrete evidence-method summaries, [artefact_emit.rs](src/compiler_frontend/ast/generic_functions/materialisation/artefact_emit.rs) frozen artefact reconstruction and summary installation before consumer projection, [sidecar_build.rs](src/compiler_frontend/ast/generic_functions/materialisation/sidecar_build.rs) generated sidecar environment build and bounded evidence closure.
- [fixed_capacity.rs](src/compiler_frontend/ast/fixed_capacity.rs): fixed construction diagnostics and immediate character-buffer construction.
- [const_values](src/compiler_frontend/ast/const_values/): module-local folded-value store, its borrowed row/value views, and constant resolution.
    - [required_calls.rs](src/compiler_frontend/ast/const_values/required_calls.rs) discovers resolved source const calls in typed expressions, including template payloads, for initializer and default preparation.
    - [binding.rs](src/compiler_frontend/ast/const_values/binding.rs): binds constant initialisers and publishes completed values separately from open template contracts.
    - [const_execution](src/compiler_frontend/ast/const_values/const_execution/): Stage 4 const body preparation, frame execution and required-call replacement. [storage.rs](src/compiler_frontend/ast/const_values/const_execution/storage.rs) separates attempt-local binding cells, aggregate allocations, projection locations and mutation permissions. [tests/](src/compiler_frontend/ast/const_values/const_execution/tests/) covers storage, publication and result accounting.
- [generic_bounds.rs](src/compiler_frontend/ast/generic_bounds.rs): static bound evidence checks.

## HIR + analysis

- [backend-facing semantic IR](src/compiler_frontend/hir/): kw — CFG, locals, TypeId, reachability.
    - [hir_builder](src/compiler_frontend/hir/hir_builder/), [hir_builder.rs](src/compiler_frontend/hir/hir_builder.rs): AST → HIR lowering state.
    - [expression_store.rs](src/compiler_frontend/hir/expression_store.rs): module-owned dense expression rows, typed payload ranges, checked compact capacities and construction-to-frozen ownership.
    - [hir_expression](src/compiler_frontend/hir/hir_expression/), [hir_statement](src/compiler_frontend/hir/hir_statement/): lowering implementation owners.
        - [hir_expression/calls.rs](src/compiler_frontend/hir/hir_expression/calls.rs), [hir_expression/fallible/external.rs](src/compiler_frontend/hir/hir_expression/fallible/external.rs) and [hir_expression/numeric.rs](src/compiler_frontend/hir/hir_expression/numeric.rs): consume the AST external-float validation fact and preserve exact success types through direct calls, fallible extraction and finite guards.
        - [hir_expression/closures.rs](src/compiler_frontend/hir/hir_expression/closures.rs) and [hir_statement/callbacks.rs](src/compiler_frontend/hir/hir_statement/callbacks.rs): closure formation with its captures, and callback contracts with their invocations.
        - [hir_expression/fallible/continuation.rs](src/compiler_frontend/hir/hir_expression/fallible/continuation.rs): native `Invoke` success/error continuations for propagation and recovery without value carriers.
        - [hir_expression/templates](src/compiler_frontend/hir/hir_expression/templates/): lowers owned runtime-template render trees and runtime slot applications through the shared accumulator path.
        - [runtime/operation_lowering.rs](src/compiler_frontend/hir/hir_expression/runtime/operation_lowering.rs): lowers resolved numeric, logical, comparison and range operations into HIR, with child views bound to the AST owner.
    - [validation](src/compiler_frontend/hir/validation/): executable-HIR internal invariant checks only; non-HIR module metadata is validated by [module_metadata.rs](src/compiler_frontend/module_metadata.rs).
        - [channels.rs](src/compiler_frontend/hir/validation/channels.rs): call, `Invoke` and `NeverCall` argument, success-slot, error-channel and Never-contract compatibility.
        - [dominance.rs](src/compiler_frontend/hir/validation/dominance.rs): definite local definitions across CFG edges, including mutually exclusive `Invoke` destinations and loop backedges.
    - [reachability.rs](src/compiler_frontend/hir/reachability.rs): function/block/external/map/runtime-cast feature facts.
    - [failure_facts.rs](src/compiler_frontend/hir/failure_facts.rs): immutable per-function failure facts projected once from typed AST bodies.
    - [private_failure_lane.rs](src/compiler_frontend/hir/private_failure_lane.rs): native success/error edges for inferred-failure private functions, preserving success slots and producer identities while routing catches and pruning unreachable handlers.
    - [hir_expression/fallible/catch.rs](src/compiler_frontend/hir/hir_expression/fallible/catch.rs): expression-local catch CFG lowering into one shared handler.
    - [hir_statement/match_captures.rs](src/compiler_frontend/hir/hir_statement/match_captures.rs): projected capture aliases shared by ordinary controls and [conditional templates](src/compiler_frontend/hir/hir_expression/templates/pattern_capture.rs).
    - [hir_statement/control_flow.rs](src/compiler_frontend/hir/hir_statement/control_flow.rs) and [hir_side_table.rs](src/compiler_frontend/hir/hir_side_table.rs): guard dispatch, capture subjects and per-block selection protection for [access conflicts](src/compiler_frontend/analysis/borrow_checker/transfer/access/conflicts.rs).
    - [hir_statement/entry_start.rs](src/compiler_frontend/hir/hir_statement/entry_start.rs): entry `start()` runtime fragment accumulator lowering.
    - [hir_statement/never_call.rs](src/compiler_frontend/hir/hir_statement/never_call.rs): lowers `HirTerminator::NeverCall` with target and arguments and no result or successor.
    - [tests/native_channel_validation_tests.rs](src/compiler_frontend/hir/tests/native_channel_validation_tests.rs): native result-channel and edge-local definition validation tests.
- [borrow_checker](src/compiler_frontend/analysis/borrow_checker/): HIR side-table access and advisory optional-transfer facts. kw — exclusivity, optional transfer, aliases.
    - [engine.rs](src/compiler_frontend/analysis/borrow_checker/engine.rs): fixed-point flow.
    - [transfer.rs](src/compiler_frontend/analysis/borrow_checker/transfer.rs), [transfer/](src/compiler_frontend/analysis/borrow_checker/transfer/): access policy.
        - [transfer/observations.rs](src/compiler_frontend/analysis/borrow_checker/transfer/observations.rs): mutation checkpoints and backward demand for retained map keys and lookup results.
        - [transfer/tests/invoke_edge_tests.rs](src/compiler_frontend/analysis/borrow_checker/transfer/tests/invoke_edge_tests.rs): selected-edge initialisation and retirement of previous `Invoke` outcomes.
    - [state.rs](src/compiler_frontend/analysis/borrow_checker/state.rs): lattice.
    - [diagnostics.rs](src/compiler_frontend/analysis/borrow_checker/diagnostics.rs).
    - [return_alias.rs](src/compiler_frontend/analysis/borrow_checker/return_alias.rs): return-provenance classification and callee-summary projection, split from the retained metadata in [metadata.rs](src/compiler_frontend/analysis/borrow_checker/metadata.rs).
    - [problem/](src/compiler_frontend/analysis/borrow_checker/problem/): the solver-independent borrow problem, including [call_effects.rs](src/compiler_frontend/analysis/borrow_checker/problem/call_effects.rs) call-boundary access and result provenance.
- [numeric_proofs](src/compiler_frontend/analysis/numeric_proofs/mod.rs): conservative bounded-integer operation and narrowing side table.

## Backends

- [reachable unsupported-feature checks](src/backends/backend_feature_validation.rs)
- [external call/package backend support](src/backends/external_package_validation.rs)
- [shared backend error surface](src/backends/backend_feature_validation.rs)
- [JS backend](src/backends/js/): HIR → JS. kw — readable JS, GC baseline, reachable emission.
    - [emitter.rs](src/backends/js/emitter.rs), [js_expr.rs](src/backends/js/js_expr.rs), [js_statement.rs](src/backends/js/js_statement.rs), [js_function.rs](src/backends/js/js_function.rs), [js_calls.rs](src/backends/js/js_calls.rs), [output.rs](src/backends/js/output.rs), [reachability.rs](src/backends/js/reachability.rs)
    - [value_use.rs](src/backends/js/value_use.rs): pre-emission text storage planning and value transport across Moth and host boundaries.
    - [runtime/numeric.rs](src/backends/js/runtime/numeric.rs): demand-emitted numeric helpers, including explicit-precision external binary-float validation with carrier rejection before rounding.
    - [runtime](src/backends/js/runtime/): helpers for strings/maps/casts.
        - [float_power.js](src/backends/js/runtime/float_power.js): demand-emitted fdlibm binary64 power shared by checked Float32/Float64 operations.
- [Wasm backend](src/backends/wasm/): experimental core Wasm. kw — HIR→LIR, linear memory, emit.
    - [backend.rs](src/backends/wasm/backend.rs): Wasm backend driver and request handling.
    - [hir_to_lir](src/backends/wasm/hir_to_lir/): semantic lowering to Wasm LIR.
    - [lir](src/backends/wasm/lir/): Wasm-neutral low IR.
    - [emit](src/backends/wasm/emit/): binary emission/sections/validation.
        - [checked_integer.rs](src/backends/wasm/emit/checked_integer.rs): checked integer trap emission, exact overflow checks and full-width power.
        - [checked_float.rs](src/backends/wasm/emit/checked_float.rs): precision-specific float arithmetic, zero-divisor checks and finite-result traps.
        - [float_power.rs](src/backends/wasm/emit/float_power.rs): portable binary64 power helper using fdlibm high/low arithmetic.
        - [float_remainder.rs](src/backends/wasm/emit/float_remainder.rs): exact dividend-sign binary64 remainder using integer significands.
        - [text_helpers.rs](src/backends/wasm/emit/text_helpers.rs): UTF-8 scalar counting, encoding and cursor iteration.
    - [runtime](src/backends/wasm/runtime/): imports/memory/strings.
- [HTML-Wasm artifact plan](src/projects/html_project/wasm/): bootstrap/export roots.

## HTML project

- [BackendBuilder implementation](src/projects/html_project/html_project_builder.rs)
- [HTML document assembly](src/projects/html_project/output_plan.rs), [root-slot interpretation](src/projects/html_project/html_slot_plan.rs), [document_shell.rs](src/projects/html_project/document_shell.rs), [document_config.rs](src/projects/html_project/document_config.rs)
- [compile_input.rs](src/projects/html_project/compile_input.rs), [diagnostics.rs](src/projects/html_project/diagnostics.rs), [js_path.rs](src/projects/html_project/js_path.rs), [path_policy.rs](src/projects/html_project/path_policy.rs): build inputs/policy.
- [external_js](src/projects/html_project/external_js/): provider-backed JS imports, runtime modules/assets/glue.
    - [parser](src/projects/html_project/external_js/parser/mod.rs): annotation extraction, JS export/import scanning and binding orchestration.
        - [binding.rs](src/projects/html_project/external_js/parser/binding.rs): annotation/export matching, signature and type validation, U32 literal materialisation and runtime-import deduplication.
- [binding_packages](src/projects/html_project/binding_packages/): builder-owned binding packages for HTML projects.
    - [@builder/web packages](src/projects/html_project/binding_packages/web/mod.rs): shared registration of every built-in `@builder/web/*` JS asset. The assets and their living-design READMEs ship under `packages/builder/web/` (see the Moth source packages entry); node-run asset tests live in [web/tests/](src/projects/html_project/binding_packages/web/tests/).
- [moth_template](src/projects/html_project/moth_template/): direct .mtf request normalization, content-source discovery and output packaging around the compiler's [Moth template service](src/compiler_frontend/single_source_compilation/moth_template.rs), retaining per-document source contexts with warnings.
- [HTML scaffold](crates/moth-cli/src/scaffold/): CLI-owned project creation and terminal prompts.

## Tests/tooling

- [integration test runner](src/compiler_tests/integration_test_runner/): manifest fixtures, expectations, execution, and assertion-family owners under [assertions](src/compiler_tests/integration_test_runner/assertions/). Production code, not `#[cfg(test)]`.
- [configuration input-origin tests](src/compiler_tests/config_input_origin_tests.rs): structured profile and input-origin diagnostics from independent real project builds.
- [external float registration tests](src/compiler_tests/external_float_registration_tests.rs): real projects with directly registered raw F64 functions, canonical frontend compilation and generated-JS runtime proof of binary64 width, finite validation and direct postfix-return error delivery.
- [frontend stage-boundary tests](src/compiler_frontend/tests/frontend_pipeline_tests.rs): one stage at a time, for handoffs a stage-local test cannot see. Not the canonical sequence — that is `compile_module`.
- [source/MON syntax parity](src/compiler_tests/mon_syntax_parity/mod.rs): actual compiler-source and public codec fixtures, grouped by syntax family, with expected exact-width typed values and rejection reasons. [gaps.rs](src/compiler_tests/mon_syntax_parity/gaps.rs) owns executable intentional differences and undelivered source-capability cases.
- [architecture boundary rules](xtask/src/architecture_boundary.rs): the compiler/build dependency direction the source audit enforces.
- [first-party package dependency audit](xtask/src/first_party_deps.rs): scoped first-party implementation-root validation for manifests, vendored roots and lexically classified JavaScript module imports, using [first-party JavaScript inventory](src/first_party_js/mod.rs).
- [integration fixtures](tests/cases/): expect.toml backend matrices.
- [subsystem unit tests](src/): `*/tests` and module tests throughout src/.
- [in-process compiler benchmark API](src/benchmarking/): for xtask/dev tooling.
- [benchmark/report/check/profile tooling](xtask/), including the [repeat and thread-count stress lanes](xtask/src/stress.rs) and the [scaling-series growth-exponent lane](xtask/src/bench_scaling.rs).
- [perf cases/data/summaries](benchmarks/): local-data ignored.

## Docs

- [docs entry point](docs/): comprehensive compiler and language documentation.
- [compiler design overview](docs/compiler-design-overview.md)
- [build system design overview](docs/build-system-design.md)
- [language semantics reference index](docs/developer-docs/language/overview.mtf)
- [Channels](docs/docs/async/@entry.moth) and [canonical V1 source contract](docs/docs/async/channels.mtf): invocation-owned tasks, channels, readiness selection, cancellation, suspension and host integration (implementation deferred).
- [Constrained closures](docs/docs/closures/@entry.moth) introduces callbacks. [closures.mtf](docs/docs/closures/closures.mtf) owns their signatures, captures, invocation and retention.
- [Templates](docs/docs/templates/@entry.moth) covers bracket construction, slots, slot loops and control flow. [Template directives](docs/docs/template-directives/@entry.moth) covers directive heads, comments and formatters.
- [general directives](docs/docs/directives/directives.mtf); [directive contributor routing](docs/docs/directives/overview.mtf)
- [Constraint contracts and structured comments](docs/constraint-and-structured-comments-design.md): design behind execution constraints and documentation comments, with the constraint work that remains.
- [Verified constraints with Moth predicates](docs/verified-constraints-proposal.md): pending late-beta design for user-authored, importable mathematical specifications.
- [entry metadata and builder slots](docs/docs/project-structure/entry-config.mtf)
- [memory management design](docs/developer-docs/memory-management/overview.mtf)
- [codebase style guide](docs/developer-docs/style-guide/style-guide.mtf)
- [language cheatsheet](docs/docs/cheatsheet/moth-language-cheatsheet.mtf)
- [Core package pages](docs/docs/packages/core/@entry.moth): [@core/html](docs/docs/packages/core/html/@entry.moth) and [@core/css](docs/docs/packages/core/css/@entry.moth), plus the binding-backed Core packages. [Builder package pages](docs/docs/packages/builder/@entry.moth) hold the opt-in builder packages.
- [docs website source](docs/docs/); [developer docs source](docs/developer-docs/); [generated output](docs/_release/)
- [docs site support package](docs/docs_styles/@package.moth): project-local `@docs_styles` helpers and assets for the docs pages.
- [language support progress matrix](docs/docs/progress/@entry.moth)
- [planned work and implementation plans](docs/roadmap/)
