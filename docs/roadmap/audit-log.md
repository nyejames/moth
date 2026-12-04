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
| `projects.dev_server.static_files` | `src/projects/dev_server/static_files.rs` request decoding, path validation, page and asset resolution, redirects, MIME types, known HTML entries and client injection; GET static request parsing, origin dispatch, failure-page substitution, immutable response capture and transmission in `src/projects/dev_server/http.rs`; related snapshot state and capture/publication in `state.rs` and `build_loop.rs`, routing helpers and focused static/HTTP tests. Excludes SSE, runtime-report POST processing, rebuild scheduling, watcher logic, compiler workers and general server lifecycle. | Correctness 2026-11 @72330758a |
| `projects.html_runtime_glue` | All six modules under `src/projects/html_project/external_js/runtime_glue/`: referenced export selection, generated wrapper source, import-map assembly, runtime module paths/emission and URL handling. Includes the relevant `external_js/tests/runtime_glue_tests.rs` assertions and their direct producer/consumer handoffs. Excludes external package registration, HTML template input, the wider JS backend and general build orchestration. | Redundancy 2026-11 AUD-0026 |
| `build.output_publication` | `src/build_system/output/**` - output destination and root preparation, emission, manifest ownership, stale cleanup and publication, with `src/build_system/tests/build_cleanup_tests.rs` and subsystem tests. | Correctness 2026-11 @d6b323082 `partial (manifest read/write, cleanup and current/retained path identity handoff through writer/orchestrator; selected cleanup and path tests; excludes exhaustive platform/root policy, deferred resource IO and concurrent filesystem mutation; static trace only, tests not run)` |
| `crates.moth_host.contracts` | `crates/moth-host/src/**` - semantic host descriptors, binding identities, requirement ordering, export selection and preflight, with direct compiler requirement producer/consumer handoff. Excludes physical ABI and runtime installation. | Redundancy 2026-11 AUD-0027 `partial` `stale` |
| `crates.moth_mon.codec_resource_accounting` | Standalone MON typed writer, schema completion/default cloning and matching reader handoff for per-value and per-map-entry node, decoded-byte and output budgets. Includes relevant writer, reader and public resource tests; excludes compiler parity, shared numeric materialisation internals and general schema preparation. | Correctness 2026-11 @f6e65e4d6 `partial (writer and completion, reader map parsing and validation, selected string/numeric/record budget paths and tests; not exhaustive failure-path accounting; static trace only, no tests run; active revision has no returned check runs)` `stale` |
| `frontend.directive_implementation` | Frontend directive registry/specifications, template-head compatibility and dispatch, lexical body-mode selection, source modifier capture/attachment and retained header metadata handoffs. Includes direct consumers and selected lexer, template-head and source-directive tests; excludes full TIR/const evaluation, generic materialisation, downstream config/export publication, numeric constraint verification and formatter execution semantics. | Correctness 2026-11 @f6e65e4d6 `partial (registry and lexer body-mode composition, head compatibility and immediate source/header attachment handoff; selected tests read, not executed; no exhaustive operand/formatter/body semantics; active revision has no returned check runs)` `stale`; Redundancy 2026-11 AUD-0028 `partial` `stale` |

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
- `src/compiler_frontend/headers/**`, `module_compilation/**`
- `src/compiler_frontend/compiler_messages/**` - diagnostic construction and rendering
- `src/backends/**` - JS and Wasm lowering, backend feature validation
- `src/build_system/**` outside `create_project_modules/`
- `src/projects/**`
- `docs/roadmap/**` - plans, the roadmap, benchmark records and the audit framework
