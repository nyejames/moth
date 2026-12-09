# AUD-0038: HTML project builder style

- State: `complete`
- Kind: `Style`
- Area: `projects.html_project.builder` - top-level HTML project builder modules `src/projects/html_project/*.rs`, excluding the `moth_template/`, `external_js/`, `wasm/` and `binding_packages/` subdirectories and tests
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Clippy and rustfmt state was not checked.`

## What was inspected

Audited in full (every line read, including the normal build path and the diagnostic and internal-failure paths):

- `src/projects/html_project/mod.rs`
- `src/projects/html_project/html_project_builder.rs`: `build_backend`, `validate_project_config`, `frontend_surface`, config schema registration, `compile_one_module`, `emit_planned_resource_outputs`, `is_shared_glue_output` and the diagnostic capture helpers
- `src/projects/html_project/compile_input.rs`
- `src/projects/html_project/path_policy.rs`
- `src/projects/html_project/output_plan.rs`
- `src/projects/html_project/resource_output_plan.rs`
- `src/projects/html_project/structural_url_renderer.rs`
- `src/projects/html_project/document_config.rs`
- `src/projects/html_project/document_shell.rs`
- `src/projects/html_project/html_slot_plan.rs`
- `src/projects/html_project/js_path.rs`
- `src/projects/html_project/diagnostics.rs`

Read as callee or caller context, not audited:

- `src/projects/html_project/wasm/artifacts.rs` (lines 1-210)
- `src/projects/html_project/external_js/runtime_glue/paths.rs` and `runtime_modules.rs` (path and emission helpers)
- `src/build_system/build.rs` (`ProjectEntry`, `ProjectLinkedModule`)
- Tests as caller evidence: `tests/html_project_builder_tests.rs`, `tests/js_path_tests.rs` (fixture construction), `wasm/tests/artifacts_tests.rs` (fixture construction)

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full)
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/style.md`
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`
- `docs/build-system-design.md`: opening authority text, `Architectural invariants`, `HTML project builder`, `Resource linking and output placement` and `Output ownership`

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. AUD-0025 (numeric proofs style) recorded `html_project_builder.rs` and `js_path.rs` threading as "located by search, not read", so these files have no prior Style coverage.
- AUD-0020 recorded the validation gate ordering in `compile_one_module`. F01 below preserves that order exactly.
- `docs/roadmap/open-audit-findings.md`: no candidate findings. The sibling run AUD-0037 (Redundancy, same area) covers duplicated ownership. Style findings here are limited to presentation and local structure and link to AUD-0037 where a fix overlaps.
- `docs/bug-reports.md`: no entry for these files.
- Active plans: none targets these modules.

## Findings

### AUD-0038-F01: `compile_one_module` repeats one validate-and-capture block four times

- State: `candidate`
- Kind: `Style`
- Verification: confirmed with correction (2026-12, independent verifier) - the four validate-and-capture blocks are at `html_project_builder.rs:584-695` as cited; corrected the argument count, since four (not five) of `capture_module_diagnostic`'s six arguments come from the module view.

#### Evidence

`compile_one_module` (`html_project_builder.rs:544-742`) spends lines 584-695 on four near-identical scoped blocks:

- Entry external-package support (`584-602`) and entry feature support (`604-625`).
- The same two blocks again for each linked module (`627-670`).
- The call-target gate (`674-695`).

Each block opens `backend_context.diagnostic_strings()`, calls one validator and then maps the error through a six-argument `capture_module_diagnostic` call. Four of those six arguments are fields of the same module view (`&X.executable.hir`, `X.source_domain`, `&X.executable.type_environment`, `&X.executable.path_table`). The `BackendFeatureValidationInput` literal is also spelled three times.

To see that the entry and linked branches do the same thing, a reader has to compare about 90 lines field by field. The module does already have the right shape for this: `first_authored_spans` in `resource_output_plan.rs:501-516` iterates the entry view and linked views as one list.

#### Counter-explanation tested

- *Gate ordering must stay visible* (AUD-0020: external support, then per-module feature support, then linked targets, so a callee's diagnostic keeps precedence). A helper `validate_module_for_target(view, target, backend_context)` called for the entry and then for each linked module, followed by the explicit call-target gate, keeps that exact order and makes it easier to read.
- *Scoped re-borrows are required.* `diagnostic_strings()` borrows `backend_context` mutably. A helper that takes `&mut BackendBuildContext` keeps that constraint in one place.

#### Violated contract or cost

Style guide: "Readable Rust style" (named steps, avoid duplicated success or error paths that are hard to compare) and "Centralise repeated diagnostic construction". Any change to capture context, such as adding a domain handle, needs four synchronised edits.

#### Root owner

`html_project_builder.rs::compile_one_module`.

#### Suggested correction

Non-authorising. Extract one helper that runs external-package and feature validation for a `(module, reachability, source_domain)` view and captures failures once. Call it for the entry and then for each linked module, then run the call-target gate. `capture_module_diagnostic` could take the module view rather than four of its fields.

#### Fix scope and preserved invariants

Limited to `html_project_builder.rs`. Preserve validation order, diagnostic identity, frozen identity attachment and the first-failure-wins behaviour.

#### Required validation

The backend feature validation unit and integration cases covered by AUD-0020, plus HTML JS and HTML-Wasm rejection cases.

#### Linked findings

AUD-0038-F04 (the capture helper chain), AUD-0037-F02 (per-entry records).

### AUD-0038-F02: `build_backend` is a 256-line function that interleaves six phases

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `build_backend` spans `html_project_builder.rs:146-402` with ten `diagnostic_strings()` blocks at the cited lines, the homepage rule split across three places and the commented `(PathBuf, usize)` tuple.

#### Evidence

`HtmlProjectBuilder::build_backend` (`html_project_builder.rs:146-402`) does all of the following in one body:

1. Config parsing (`154-174`).
2. The no-entry rule (`176-194`).
3. A 130-line per-entry loop (`216-348`) that derives the route, reserves the page and Wasm paths, builds the URL renderer and slot plan, compiles, reserves the artefact paths, deduplicates outputs through `output_path_owners: HashMap<PathBuf, (PathBuf, usize)>` and tracks homepage and first-route candidates.
4. Entry-page selection (`349-351`).
5. Provider and runtime-module planning (`353-383`).
6. Resource emission (`384-393`).

Ten `{ let mut diagnostic_strings = backend_context.diagnostic_strings(); ... }` blocks (`155`, `182`, `234`, `242`, `266`, `289`, `319`, `358`, `370`, `385`) break up the flow. The homepage logic is split across `205-209`, `336-347` and `349-351`, so the rule "real homepage, else lexicographically first route, else first single-file page" can only be pieced together across 150 lines. The tuple value `(PathBuf, usize)` needs a comment (`202`) to say which position is the owner and which is the index.

#### Counter-explanation tested

- *One coherent sequential process may be long* (style guide, `Function size`). The phases here have separate inputs and failure modes: config, per-entry planning, output deduplication and build-wide runtime or resource planning. The function reads as a list of interleaved mechanics rather than named steps.
- *Re-borrow blocks are forced by `compile_one_module(…, backend_context)`.* True. Named per-phase helpers that take the context would localise them instead of spreading ten across the body.

#### Violated contract or cost

Style guide: functions usually under about 200 lines, the main function reads as a sequence of named steps, and named structs instead of tuple positions. A maintainer changing homepage selection or output deduplication has to read the whole loop.

#### Root owner

`html_project_builder.rs::build_backend`.

#### Suggested correction

Non-authorising. Extract named steps along the existing seams: `plan_entry_outputs` (route, reservations, renderer, slots), an output collector that owns `output_files`, the path owners and the glue-sharing check, a small `EntryPageSelector` that owns the homepage, first-route and single-file rule, and `plan_build_runtime_outputs` (provider assets and runtime modules). Replace the `(PathBuf, usize)` tuple with a named record.

#### Fix scope and preserved invariants

Limited to `html_project_builder.rs`. Preserve reservation order (page, Wasm companions, artefacts, providers, runtime modules), deterministic output order, `entry_page_rel` selection and diagnostic identity.

#### Required validation

`html_project_builder_tests`, the dev-server entry-page selection tests and the HTML directory-build integration cases.

#### Linked findings

AUD-0037-F01 (removes part of the resource-emission step), AUD-0038-F01.

### AUD-0038-F03: `HtmlJsCompileInput` spells long type paths inline, including an already imported `HashMap`

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `js_path.rs:101-119` spells the three maps with `std::collections::HashMap` and full identity paths although `HashMap` is imported at `:40` and used unqualified at `:79`.

#### Evidence

`js_path.rs:101-119` declares three name-map fields as `Arc<std::collections::HashMap<crate::compiler_frontend::semantic_identity::OriginFunctionId, String>>` and similar, spread over 19 lines. `std::collections::HashMap` is already imported at `js_path.rs:40` and used unqualified at `js_path.rs:79`. The three identity types are not imported. The pattern was copied from `ProjectEntry` / `ProjectLinkedModule` in `src/build_system/build.rs:1667-1695` (outside this area).

#### Counter-explanation tested

- *Fully qualified paths show the owning stage.* The style guide asks for short qualified paths only where they help local reasoning and says long paths, "including types used only in signatures", belong at module scope. The re-qualified `HashMap` shows these spellings were copied rather than chosen.

#### Violated contract or cost

Style guide, `Imports`. The fields are hard to scan, and the struct is three times taller than its content needs.

#### Root owner

`js_path.rs`. The same pattern in `build.rs` belongs to another area and is reported as an incidental lead.

#### Suggested correction

Non-authorising. Import `OriginFunctionId`, `ModulePrivateExecutableIdentity` and `GeneratedFunctionIdentity` at module scope and use the imported `HashMap`. If AUD-0037-F02 removes this record, the finding resolves with it.

#### Fix scope and preserved invariants

`js_path.rs` only. Types are unchanged.

#### Required validation

`cargo check`.

#### Linked findings

AUD-0037-F02.

### AUD-0038-F04: HTML diagnostic capture helpers make most callers spell unused arguments

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - eight of nine `capture_html_diagnostic` calls pass `None, || None`, `html_config_diagnostic` wraps an immediately called closure for two callers, and `generated_source_identity_handle` hides a non-empty test in `keys().next().map(..)`.

#### Evidence

- `capture_html_diagnostic(diagnostic, root_string_table, environment, path_table: impl FnOnce() -> Option<Arc<PathTable>>)` (`diagnostics.rs:158-172`) has nine call sites. Eight pass `None, || None`: `html_project_builder.rs:187`, `794`, `823`, `html_slot_plan.rs:262`, `resource_output_plan.rs:220`, `395`, `437` and `652`. Only `capture_module_diagnostic` (`html_project_builder.rs:95-110`) supplies a type environment and path table.
- `html_config_diagnostic` (`diagnostics.rs:138-143`) takes a closure that builds an `InvalidConfigReason` from the string builder and then calls it right away. Its two callers (`duplicate_html_output_path_diagnostic`, `no_entry_root_diagnostic`) could build the reason inline, as `resource_output_path_reserved_diagnostic` already does a few lines later (`diagnostics.rs:81-94`).
- Module diagnostics pass through three layers: `capture_module_diagnostic`, `attach_module_source_identity` and `generated_source_identity_handle` (`html_project_builder.rs:72-110`). The innermost layer expresses "only when the HIR has generated functions" as `hir.function_ids_by_generated.keys().next().map(|_| match …)`, which hides a non-empty test inside a mapping. Nothing says why generated functions decide whether a frozen identity handle is attached.

#### Counter-explanation tested

- *One general capture function keeps one capture lane.* Keeping a single implementation is right. The problem is the call shape: a two-argument entry point for the common case, delegating to the general one, removes 16 placeholder arguments without adding a second lane.
- *The lazy path-table closure avoids an `Arc` clone.* That benefit applies only to the one caller that has a table.

#### Violated contract or cost

Style guide: avoid clever Rust and closures that add nothing, make data flow obvious, and centralise repeated diagnostic construction. Readers repeatedly parse `None, || None` and a closure-returning-reason pattern to find that neither carries information.

#### Root owner

`diagnostics.rs` and the module-diagnostic helpers in `html_project_builder.rs`.

#### Suggested correction

Non-authorising. Give the context-free case its own short capture function, or pass the optional type context as one `Option` of a small struct. Inline `html_config_diagnostic` into its two callers. Rewrite `generated_source_identity_handle` as an explicit `is_empty` early return with a one-line reason, or fold it into `capture_module_diagnostic`.

#### Fix scope and preserved invariants

`diagnostics.rs`, `html_project_builder.rs`, `html_slot_plan.rs`, `resource_output_plan.rs`. Preserve frozen identity attachment rules, diagnostic codes and captured context.

#### Required validation

`html_project` unit tests that assert diagnostic reasons (`resource_output_plan_tests`, `html_slot_plan_tests`, `html_project_builder_tests`).

#### Linked findings

AUD-0038-F01.

### AUD-0038-F05: `parse_required_string` is misnamed and steered by a positional boolean

- State: `candidate`
- Kind: `Style`
- Verification: confirmed (2026-12, independent verifier) - `parse_required_string` returns the default when absent and takes a positional `reject_empty` flag at four call sites, only `html_lang` passing `true` (`document_config.rs:48-112`).

#### Evidence

`parse_required_string(raw_value, key, default, reject_empty: bool, config, string_table)` (`document_config.rs:95-112`) returns `default` when the value is absent, so the setting is optional with a default, not required. Its four call sites pass bare `true` or `false` in fourth position (`document_config.rs:48-91`). Only `html_lang` passes `true`. `parse_optional_string` (`document_config.rs:114-129`) always rejects empty values, so empty-value policy is split between a function name and a flag.

#### Counter-explanation tested

- *The flag avoids a third helper.* An enum (`EmptyValue::Reject` / `Allow`) or a separate `parse_non_empty_string_with_default` for the single `html_lang` case keeps the same number of helpers and makes each call self-describing. The current name misstates the contract for every caller.

#### Violated contract or cost

Style guide, `Naming` and `Avoid clever Rust` ("boolean-heavy APIs where an enum would explain the state"). A reader of `parse_html_document_config` cannot tell which settings reject empty strings without opening the helper.

#### Root owner

`document_config.rs`.

#### Suggested correction

Non-authorising. Rename to reflect the default (for example `parse_string_with_default`) and replace `reject_empty` with a named enum or a dedicated non-empty variant for `html_lang`.

#### Fix scope and preserved invariants

`document_config.rs` only. Preserve defaults and the `EmptyProjectSetting` diagnostic for `html_lang` and `html_favicon`.

#### Required validation

`document_config_tests`.

#### Linked findings

None.

## Checked and clean

- **`mod.rs`.** It maps the module and states the placement and URL owner split. Its `#[cfg(test)]` gating of `moth_template` is justified in place. It does not describe every child, but that is a Comments matter and was not filed.
- **`resource_output_plan.rs`.** Byte-free planning reads as named steps: `plan_entry`, then `plan_union`, then `plan_one_origin`. Failure lanes are explicit (authored diagnostic versus internal failure, with the reason documented at `633-681`). `plan_one_origin` is long but cohesive. `OriginAuthoredSpans` fields use bare `pub` inside a `pub(crate)` type, which is harmless.
- **`structural_url_renderer.rs`.** It is small and focused. `render_resource_origin` uses named intermediates for the relative-URL computation, and the `iter::repeat_n` and `take_while` chain is simple and commented.
- **`document_shell.rs`.** It resolves first and renders second (`resolve_html_document`, then `render_resolved_document`), as named steps. Escaping happens at each output context, and the explicit-empty versus absent title rule is commented.
- **`html_slot_plan.rs`.** The slot match is grouped and readable. Stylesheet classification is a pure function with a separate diagnostic mapper, and the head deduplication buckets are commented.
- **`output_plan.rs` and `path_policy.rs`.** Route derivation reads clearly and every failure is a typed `InfrastructureFailure`. Their data-shape issues are filed as Redundancy (AUD-0037-F03) or noted there.
- **`js_path.rs` script assembly.** `render_runtime_bootstrap_script_html`, `append_runtime_bootstrap` and `append_startup_lifecycle` are verbose `push_str(&format!(…))` sequences, but they read top to bottom like the emitted JavaScript. The `</` seam handling is commented. The `(String, Vec<String>)` return of `render_entry_fragments` is destructured into named bindings at both callers, so a named struct would add little. Not filed.
- **`register_html_fields`.** Twelve explicit `register_field` calls (`html_project_builder.rs:502-541`) are repetitive but flat and greppable by key. A data table was weighed as an alternative and judged a preference. Not filed.
- **`unwrap` and `expect`.** The two `expect` calls in `frontend_surface` (`html_project_builder.rs:428`, `474`) and the schema `expect` calls guard compiler-owned static registration, with messages naming the invariant. `debug_assert!` in `render_runtime_bootstrap_script_html` guards an internal pairing. No user input reaches a panic in this area.

## Limitations

- Static inspection only. Clippy and rustfmt were not run.
- Subdirectories were read only as callees. Style issues seen there (the inline paths in `build.rs`, the `expect` calls in `wasm/artifacts.rs`) are reported as leads or under AUD-0037, not as coverage.
- No syntax-migration or const-execution code is present in this area, so nothing was excluded.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: `compile_one_module`, `build_backend`, the module-diagnostic helper chain, every `capture_html_diagnostic` call site, `HtmlJsCompileInput` imports and `document_config.rs` against the style guide sections each finding cites.
- Result: 4 confirmed (F02, F03, F04, F05), 1 confirmed with correction (F01), 0 rejected. All five remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
