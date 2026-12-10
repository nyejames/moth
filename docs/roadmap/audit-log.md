# Audit Log

What has been audited, where, and when. This is a record, not a permission list.

- [Audit guide](./audit-guide.md)
- [Audit-kind index](./audit-kinds/README.md)
- [Open audit findings](./open-audit-findings.md)
- [Completed audits log](./completed_audits_log.md)
- [Audit reports](./audits/README.md)

## How to use this

**Looking for work?** Scan for areas with no entry for a kind, or an old one. Never-audited code is the best default target.

**Finished an audit?** Add or update the row for the area you covered. Record only the kind you ran.

**Area not listed?** Add it. An audit registers the area it needs as part of its run - see the audit guide. Do not stop because a row is missing.

**Changed code materially?** Mark the affected row stale. Ordinary implementation never records new coverage.

## Entry format

Formal audits use `Kind YYYY-MM AUD-####`. New Correctness audits use
`Correctness YYYY-MM @<commit>` without a report ID. The commit identifies the
revision inspected. Existing Correctness entries with `AUD-####` remain valid
historical records and are not migrated.

Add `partial` and the inspected subset or exclusions directly to a lightweight
Correctness entry. The `Covers` column defines the area a complete run claims.
Prefer a narrower area row if a partial note would become long. Formal audit
reports retain their detailed coverage and limitations. Both formats may include
`stale` when material changes invalidate the recorded coverage.

For example:

```text
Correctness 2026-11 @a1b2c3d
Correctness 2026-11 @a1b2c3d `partial (only parser heads, not recovery)`
Redundancy 2026-11 AUD-0022 `partial`
```

The qualifiers mean:

| Qualifier | Meaning |
|---|---|
| *(none)* | The whole area was inspected for that kind. |
| `partial` | Only part of the area was inspected. Formal reports describe the limit, while lightweight Correctness entries name it here. |
| `stale` | The recorded coverage has changed materially since that audit. |

Coverage is not quality. An audited area may still have formal findings or bugs
in `docs/bug-reports.md`. Recording an incidental issue never records coverage.

## Audited areas

| Area | Covers | Audited |
|---|---|---|
| `tests.harness` | `src/compiler_tests/integration_test_runner/**`, `src/compiler_tests/{test_support,test_fs,test_diagnostics}.rs`, `src/compiler_frontend/tests/frontend_pipeline_tests.rs`. Excludes the fixture directories, which `tests.cases` owns. | — |
| `tests.support` | Test-only support and helper modules under `src/**/tests/` and `src/**/test_support.rs` | Redundancy 2026-08 AUD-0001 `partial` `stale` |
| `tests.cases` | `tests/cases/manifest.toml` and every `tests/cases/*/` fixture | — |
| `build.stage0` | `src/build_system/create_project_modules/**` - source discovery, preparation, module identity and graph, wave scheduling and publication | Performance 2026-08 AUD-0002 `partial` `stale` |
| `feature.runtime_assertion_messages` | Assertion messages and call arguments end to end: `ast/expressions/{call_arguments,call_argument,call_validation}.rs` and `ast/statements/asserts.rs` through AST finalization and HIR validation into the JS and Wasm backends | Correctness 2026-08 AUD-0003 `stale` |
| `frontend.tokenizer` | `src/compiler_frontend/tokenizer/**` - lexer, tokens, numeric scanning, text modes, line scanning, newline handling, and the tokenizer test files | Correctness 2026-10 AUD-0005 `stale`; Redundancy 2026-10 AUD-0014 `partial` `stale` |
| `frontend.symbols` | `src/compiler_frontend/symbols/**` - string interning with fork/merge/freeze, complete-path interning (`PathId`, `PathInternerBuilder`, `PathTable`), `InternedPath`, identifier and reserved-name policy, compiler-owned symbol preseeding, dependency identities, and the symbols test files | Correctness 2026-09 AUD-0006 `stale` |
| `contract.numeric_profile.frontend_runtime` | Numeric-profile and folded-value handoff across frontend, build/config/template services, HTML-JS lowering, foreign Error projection and integration evidence. Excludes full Wasm scalar execution and unmodified consumers. | Correctness 2026-09 AUD-0007 `partial` `stale` |
| `contract.numeric_profile.regression_tests` | Template fixed-scalar, const-template range and external-JS fallible wrapper regression cases and Rust generated-wrapper tests. Excludes the remainder of `tests.cases` and backend tests. | Tests 2026-09 AUD-0008 `partial` `stale` |
| `contract.mon_source_parity` | MON reader/schema in `crates/moth-mon` versus compiler tokenizer and parser source construction; shared lexical policy in `crates/moth-lexical` | Correctness 2026-10 AUD-0009 `partial` `stale`; Correctness 2026-10 AUD-0013 `partial` `stale` |
| `tests.mon_syntax_parity` | `src/compiler_tests/mon_syntax_parity/**`, `crates/moth-mon/src/tests/**` and `xtask/src/first_party_deps/tests.rs` | Tests 2026-10 AUD-0010 `partial` `stale` |
| `crates.moth_mon.reader` | `crates/moth-mon/src/reader.rs` trivia walking, payload lookahead and consumed-end state | Redundancy 2026-10 AUD-0011 `partial` |
| `frontend.optional_defaults` | Optional parameters and fields with a present default; this audit inspected only the reproduced explicit-value override behavior | Correctness 2026-10 AUD-0012 `partial` `stale` |
| `crates.moth_mon.schema` | Field validation and preparation in `crates/moth-mon/src/schema.rs`, including the `prepare_fields` to `prepare_field` handoff | Redundancy 2026-10 AUD-0015 `partial` |
| `docs.empty_container_contract` | Accepted empty-map and empty-collection semantics across public references, status and related examples | Documentation 2026-10 AUD-0016 `partial` `stale` |
| `frontend.statement_boundary_diagnostics` | User diagnostics for statement terminators, scope closers and expression ends, and the diagnostic construction path those reports use. This run inspected the statement dispatcher, header body capture, start-body EOF, initializer open-construct scan, and expression-end delimiter reporting. | Diagnostics 2026-11 AUD-0017 `partial` `stale` |
| `frontend.source_directive_parsing` | Recognition, operand capture and attachment of source directives in header preparation and statement position. Excludes template-head directives and later export/config application. | Correctness 2026-11 AUD-0018 `partial` `stale` |
| `frontend.function_body_parsing` | Statement parsing inside function bodies after header capture of the body range, including nested block closers and whether later statements are absorbed by an unclosed inner block. This run did not exhaust match-arm, multi-bind or generic-body parsers. | Correctness 2026-11 AUD-0019 `partial` `stale` |
| `backends.feature_validation` | Target-contract validation in `src/backends/backend_feature_validation.rs` (Wasm arms only; the `Js` arm is an intentional no-op). This run did not inspect `external_package_validation.rs`, nested generic-instance occurrences, or every `MOTH-RULE-0064` fixture. | Correctness 2026-11 AUD-0020 `partial` `stale` |
| `contract.constraints.selected_evidence` | Constraint evidence from release-folded and skipped AST calls through HIR projection, convergence and generated-instance witness diagnostics. Excludes full generic materialisation, const evaluation and backend arithmetic implementations. | Correctness 2026-11 AUD-0021 `partial` `stale` |
| `analysis.numeric_proofs` | Bounded-integer proof side table: `src/compiler_frontend/analysis/numeric_proofs/mod.rs`, its production invocations in `module_compilation/service.rs` and `generated/{convergence,materialisation}.rs`, publication on `ModuleExecutable`, threading through `projects/html_project`, and the backend proof queries in `backends/js/{reachability,js_statement,emitter,js_function}.rs` and `backends/wasm/hir_to_lir/stmt.rs`. Excludes the wider JS numeric carrier and runtime kernels, Wasm LIR emission and test modules. | Redundancy 2026-11 AUD-0022 `partial` `stale`; Performance 2026-11 AUD-0023 `partial` `stale`; Comments 2026-11 AUD-0024 `partial` `stale`; Style 2026-11 AUD-0025 `partial` `stale` |
| `projects.dev_server.static_files` | `src/projects/dev_server/static_files.rs` request decoding, path validation, page and asset resolution, redirects, MIME types, known HTML entries and client injection; GET static request parsing, origin dispatch, failure-page substitution, immutable response capture and transmission in `src/projects/dev_server/http.rs`; related snapshot state and capture/publication in `state.rs` and `build_loop.rs`, routing helpers and focused static/HTTP tests. Excludes SSE, runtime-report POST processing, rebuild scheduling, watcher logic, compiler workers and general server lifecycle. | Correctness 2026-11 @72330758a `stale` |
| `projects.html_runtime_glue` | All six modules under `src/projects/html_project/external_js/runtime_glue/`: referenced export selection, generated wrapper source, import-map assembly, runtime module paths/emission and URL handling. Includes the relevant `external_js/tests/runtime_glue_tests.rs` assertions and their direct producer/consumer handoffs. Excludes external package registration, HTML template input, the wider JS backend and general build orchestration. | Redundancy 2026-11 AUD-0026 |
| `build.output_publication` | `src/build_system/output/**` - output destination and root preparation, emission, manifest ownership, stale cleanup and publication, with `src/build_system/tests/build_cleanup_tests.rs` and subsystem tests. | Correctness 2026-11 @d6b323082 `partial (manifest read/write, cleanup and current/retained path identity handoff through writer/orchestrator; selected cleanup and path tests; excludes exhaustive platform/root policy, deferred resource IO and concurrent filesystem mutation; static trace only, tests not run)` `stale` |
| `crates.moth_host.contracts` | `crates/moth-host/src/**` - semantic host descriptors, binding identities, requirement ordering, export selection and preflight, with direct compiler requirement producer/consumer handoff. Excludes physical ABI and runtime installation. | Redundancy 2026-11 AUD-0027 `partial` `stale` |
| `crates.moth_mon.codec_resource_accounting` | Standalone MON typed writer, schema completion/default cloning and matching reader handoff for per-value and per-map-entry node, decoded-byte and output budgets. Includes relevant writer, reader and public resource tests; excludes compiler parity, shared numeric materialisation internals and general schema preparation. | Correctness 2026-11 @f6e65e4d6 `partial (writer and completion, reader map parsing and validation, selected string/numeric/record budget paths and tests; not exhaustive failure-path accounting; static trace only, no tests run; active revision has no returned check runs)` `stale` |
| `frontend.directive_implementation` | Frontend directive registry/specifications, template-head compatibility and dispatch, lexical body-mode selection, source modifier capture/attachment and retained header metadata handoffs. Includes direct consumers and selected lexer, template-head and source-directive tests; excludes full TIR/const evaluation, generic materialisation, downstream config/export publication, numeric constraint verification and formatter execution semantics. | Correctness 2026-11 @f6e65e4d6 `partial (registry and lexer body-mode composition, head compatibility and immediate source/header attachment handoff; selected tests read, not executed; no exhaustive operand/formatter/body semantics; active revision has no returned check runs)` `stale`; Redundancy 2026-11 AUD-0028 `partial` `stale` |
| `backends.js.lowering` | Top-level JS lowering modules `src/backends/js/*.rs` (emitter, js_statement, js_expr, js_function, js_calls, reachability, value_use, symbols, identifiers, lookups, output, mod). Excludes `runtime/**`, `package_bindings/**`, `numeric_carrier.rs`, `tests/**` and Wire/Route-only `RouteConstruct` lowering. | Redundancy 2026-12 AUD-0029 `stale`; Style 2026-12 AUD-0030 |
| `backends.js.runtime` | JS runtime helper generation and package bindings: `src/backends/js/runtime/**` (Rust emitters plus `float_power.js`), `src/backends/js/package_bindings/**` (including `io_input.js`) and `src/backends/js/numeric_carrier.rs`. Excludes the other top-level JS lowering files, `src/backends/js/tests/**` and the HTML runtime glue covered by AUD-0026. | Redundancy 2026-12 AUD-0031 `stale`; Comments 2026-12 AUD-0032 `stale` |
| `backends.wasm.hir_to_lir` | HIR to Wasm LIR lowering in `src/backends/wasm/hir_to_lir/**`. Excludes `wasm/{lir,emit,runtime}/**`, top-level wasm files, tests, the numeric-proof query in `stmt.rs` (covered by AUD-0022 to AUD-0025) and Wire/Route-only paths. | Redundancy 2026-12 AUD-0033; Style 2026-12 AUD-0034 |
| `backends.wasm.lir_emission` | Wasm LIR data model, module emission and runtime support: `src/backends/wasm/{lir,emit,runtime}/**` and top-level `src/backends/wasm/*.rs` (backend, request, result, debug, support, mod). Excludes `hir_to_lir/**` and tests. | Redundancy 2026-12 AUD-0035 `partial`; Comments 2026-12 AUD-0036 `partial` |
| `projects.html_project.builder` | Top-level HTML project builder modules `src/projects/html_project/*.rs` (html_project_builder, compile_input, path_policy, output_plan, resource_output_plan, structural_url_renderer, document_config, document_shell, html_slot_plan, js_path, diagnostics, mod). Excludes the `moth_template/`, `external_js/`, `wasm/` and `binding_packages/` subdirectories and tests. | Redundancy 2026-12 AUD-0037 `stale`; Style 2026-12 AUD-0038 `stale` |
| `projects.dev_server` | `src/projects/dev_server/**`: process startup and lifecycle, worker build loop and rebuild scheduling, artifact snapshot capture and publication, state, HTTP routing and static serving, runtime-report POST handling, SSE generation stream, dev-client injection, error pages and filesystem watcher. Tests excluded except as caller evidence. | Redundancy 2026-12 AUD-0039 `stale`; Comments 2026-12 AUD-0040 `stale` |
| `build.project_config` | Top-level `src/build_system/*.rs` (build.rs, backend_build_context.rs, build_profile.rs, resource_unions.rs, path_validation.rs, project_config.rs, utils.rs, mod.rs) and `src/build_system/project_config/**` - build entry orchestration, success-only project/entry/package assembly, bootstrap and `@config.moth` loading, config schema validation and application. Excludes `create_project_modules/`, `output/` and tests. | Redundancy 2026-12 AUD-0041 `partial` `stale`; Style 2026-12 AUD-0042 `partial` `stale` |
| `build.stage0.discovery` | Stage 0 source discovery and loading in `src/build_system/create_project_modules/`: `source_discovery.rs`, `source_discovery_error.rs`, `discovery_*.rs`, `source_tree_index.rs`, `source_loading.rs`, `source_package_discovery.rs`, `provider_sources.rs`, `project_roots.rs`. Excludes module graph, preparation and compilation files and tests. | Redundancy 2026-12 AUD-0043 `stale`; Comments 2026-12 AUD-0044 `stale` |
| `build.stage0.compilation` | Stage 0 module compilation scheduling and boundary publication in `src/build_system/create_project_modules/`: `compilation.rs`, `compilation/{canonical,deferred_check_only,single_file}.rs`, `compiled_boundary.rs`, `module_artifact_store.rs`, `generated_store.rs` and `config_boundary.rs`. Excludes discovery, module inventory, graph, preparation and namespace files, materialisation and const-publication lanes, and tests. | Redundancy 2026-12 AUD-0061 `partial` `stale`; Style 2026-12 AUD-0062 `partial` `stale` |
| `frontend.compiler_messages.core` | Top-level `src/compiler_frontend/compiler_messages/*.rs`, `diagnostic_types/**`, and `diagnostics/` infrastructure files (boundary_accumulator, compaction, diagnostic_string_builder, draft, extras, facts, foreign, freeze, labels, mod, prepared, record, registry, report, resource, schema, store, view). Excludes `diagnostics/families/**`, `reasons.rs`, `reason_keys.rs`, `render/**` and tests. | Redundancy 2026-12 AUD-0045 `partial` `stale`; Style 2026-12 AUD-0046 `partial` `stale` |
| `frontend.compiler_messages.render` | `src/compiler_frontend/compiler_messages/render/**`: render context, record seam, family prose, terminal, terse, dev-server and infrastructure views. Excludes syntax-shape message wording owned by the syntax migration, const prose in `templates.rs` and `render/tests/**`. | Redundancy 2026-12 AUD-0047 `stale`; Comments 2026-12 AUD-0048 `stale` |
| `frontend.source_database` | `src/compiler_frontend/source/**` - SourceDatabase, source slots/records and registration index, SourceId, LocalSpan/SourceSpan and span encoding, extended-span builders, line index, FrozenIdentityContext/handle and snapshot size limits. Direct line-index, span and snapshot consumers traced as evidence only. | Performance 2026-12 AUD-0049; Comments 2026-12 AUD-0050 `stale` |
| `frontend.paths` | `src/compiler_frontend/paths/**` - path normalization, project and dependency resolution, module roots, compile-time path bases, file references, resource identity, module resources and the path syntax table. Excludes `const_paths/**` path-literal tokenization and tests. | Redundancy 2026-12 AUD-0051 `partial` `stale`; Style 2026-12 AUD-0052 `partial` `stale` |
| `frontend.module_compilation` | `src/compiler_frontend/module_compilation/**` (service, stages, context, options, artefact, outcome, prepared, external_imports, `generated/{artefacts,constraint_convergence,known,materialisation,never_proofs,provider_materialisations,requests,transaction}`). Excludes `generated/convergence.rs` and `convergence/**`, const-publication code (const halves of provider_materialisations, `ConstExecutionLimits`), the BC-06 borrow wrappers in `stages.rs`, the ordered-allocation tail of `validate_completed_generated_record` and test modules. | Redundancy 2026-12 AUD-0053 `partial` `stale`; Style 2026-12 AUD-0054 `partial` `stale` |
| `frontend.public_interface` | `src/compiler_frontend/public_interface/**` - public interface model and view, export, direct, type, receiver, trait and evidence projection, dependency bindings, interface closure, publication validation and local finalization. Excludes const-value publication and tests. | Redundancy 2026-12 AUD-0055 `stale`; Comments 2026-12 AUD-0056 `stale` `partial` |
| `frontend.hir.lowering` | AST-to-HIR lowering: `src/compiler_frontend/hir/{hir_builder.rs,hir_builder/**,hir_expression.rs,hir_expression/**,hir_statement.rs,hir_statement/**,expression_rewrite.rs}` except `hir_expression/templates/**`. Excludes HIR validation and constraints, the private failure lane and borrow/region-specific code. | Redundancy 2026-12 AUD-0057 `partial` `stale`; Performance 2026-12 AUD-0058 `partial` |
| `frontend.hir.validation_constraints` | HIR structural validation `src/compiler_frontend/hir/validation.rs` and `hir/validation/**` except `channels.rs`, constraint facts `hir/constraint_facts/**` and constraint verification `hir/constraint_verification.rs`. Excludes Channels V1 validation, `RouteConstruct` (Wire/Route) and the HIR data-model files. | Redundancy 2026-12 AUD-0059 `stale`; Style 2026-12 AUD-0060 `stale` |
| `crates.lappet` | Lappet runtime, embedding and package crate production code in `crates/lappet/src/**`. Tests are excluded. | Redundancy 2026-12 AUD-0063; Style 2026-12 AUD-0064 |
| `feature.wiring_retirement_baseline` | Phase 0 evidence: live fixture dispositions, ordinary and deferred observers, baseline probe and sampled declaration, generic, signature, HIR, target and host handoffs. Excludes implementation of removal and global fixture/code audits. | Correctness 2026-12 @8733287c0 `partial (dual-target read/forward, Route preparation and failure, signature-only publication/privacy and generated target observations; sampled source/consumers)`; Diagnostics 2026-12 AUD-0065 `partial`; Performance 2026-12 AUD-0066 `partial`; Redundancy 2026-12 AUD-0067 `partial`; Tests 2026-12 AUD-0068 `partial`; Style 2026-12 AUD-0069 `partial`; Comments 2026-12 AUD-0070 `partial`; Documentation 2026-12 AUD-0071 `partial` |
| `feature.wiring_retirement_cutover` | Removal and surviving ordinary names, signatures, call and choice AST/HIR, diagnostics, ABI and target handoffs, former fixture ledger and support claims. | Correctness 2026-12 @b34c41070 `partial (later Wire ordering edge, canonical import and generated signature identity/privacy, choice payload completeness, sampled call access, reached/dormant generated Wasm and ABI selection; not exhaustive grammar, borrow, native lowering or platform coverage)`; Diagnostics 2026-12 AUD-0079 `partial`; Performance 2026-12 AUD-0080 `partial`; Redundancy 2026-12 AUD-0081 `partial`; Tests 2026-12 AUD-0082 `partial`; Style 2026-12 AUD-0083 `partial`; Comments 2026-12 AUD-0084 `partial`; Documentation 2026-12 AUD-0085 `partial` |
| `feature.syntax_activation_baseline` | Phase 0 actual-tree prereqs, four owner traces, positive/negative target and access controls, live ledger and local benchmark comparators. Excludes grammar implementation, complete lifetime topology, editor qualification and final cutover. | Correctness 2026-12 @c62a51bbd `partial` (G1 retirement controls and mutable const rejection; G2 freeze, profiles and bounds; G3 production borrow and H1/H3; G4 independent callable/folded transport; scoped G7 controls); Diagnostics 2026-12 AUD-0086 `partial`; Performance 2026-12 AUD-0087 `partial`; Redundancy 2026-12 AUD-0088 `partial`; Tests 2026-12 AUD-0089 `partial`; Style 2026-12 AUD-0090 `partial`; Comments 2026-12 AUD-0091 `partial`; Documentation 2026-12 AUD-0092 `partial` |
| `feature.syntax_structural_boundaries` | Current-grammar Stage 2 symbol classification and declaration routing, Stage 4 match/newline dispatch and direct lexical-sign, entry-fragment, closer and fixture controls. Outline only for Phase 4 replacements; excludes new grammar and broad target qualification. | Correctness 2026-12 @7e587aea79fa0bfc8bf75e1f81f02a0a24dfa2fd plus the audited Phase 1 candidate diff ([evidence](./evidence/syntax-phase-1-structural-boundaries.md)) `partial` (Stage 2 repeated symbols/directives and Stage 4 continuation, exact owner boundaries and named controls); Diagnostics 2026-12 AUD-0093 `partial`; Performance 2026-12 AUD-0094 `partial`; Redundancy 2026-12 AUD-0095 `partial`; Tests 2026-12 AUD-0096 `partial`; Style 2026-12 AUD-0097 `partial`; Comments 2026-12 AUD-0098 `partial`; Documentation 2026-12 AUD-0099 `partial` |
| `frontend.ast.literal-template-construction` | Ready/retained assembly of current curly literals and positional schema routing/enumeration through their immediate typed AST, folding and runtime slot consumers. Excludes grammar cutover, const publication, the wider router and complete backend coverage. | Correctness 2026-12 @4d95c9090c58dfbda1654fc7d0ae3064ff3417b6 plus the audited Phase 2 candidate diff ([evidence](./evidence/syntax-phase-2-construction.md)) `partial` (exact receivers, order, duplicate timing, capacity and slot presence/occurrence checks); Diagnostics 2026-12 AUD-0100 `partial`; Performance 2026-12 AUD-0101 `partial`; Redundancy 2026-12 AUD-0102 `partial`; Tests 2026-12 AUD-0103 `partial`; Style 2026-12 AUD-0104 `partial`; Comments 2026-12 AUD-0105 `partial`; Documentation 2026-12 AUD-0106 `partial` |

The Stage 4 [const corrective checkpoint](plans/const-functions-evaluation-foundation-and-semantics-plan.md#corrective-checkpoint-before-phase-5)
adds targeted evidence for deterministic scope identity and numeric, cast and recovery parity.
It does not refresh the full correctness coverage of `frontend.symbols`,
`contract.numeric_profile.frontend_runtime` or `frontend.function_body_parsing`. The
release-only AST folding inspected by `contract.constraints.selected_evidence` no longer exists;
its replacement regression compares the real debug and release build-service handoffs.

## Never audited

Areas with no row above and no coverage of any kind. This list is deliberately coarse - it exists so the gap is visible, not to partition the codebase in advance. Take one, name the part you can actually cover, and add a row.

AUD-0004 measured 771 of 791 production `.rs` files as having no owner under the registry taxonomy that preceded this log. That figure is a historical ownership measurement, not a recount of the areas below under the current model.

- `src/compiler_frontend/ast/**` - AST semantics, constant folding, templates and TIR
- `src/compiler_frontend/headers/**`
- `src/compiler_frontend/compiler_messages/diagnostics/families/**`, `reasons.rs` and `reason_keys.rs` - the per-family diagnostic catalogue
- `src/backends/external_package_validation.rs`
- `src/projects/**` outside the dev server, the top-level HTML builder modules and the runtime glue, for example `html_project/{moth_template,external_js,wasm,binding_packages}/`, `check.rs` and `settings.rs`
- `docs/roadmap/**` - plans, the roadmap, benchmark records and the audit framework
