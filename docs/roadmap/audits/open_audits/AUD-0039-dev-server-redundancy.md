# AUD-0039: Dev server redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `projects.dev_server` - `src/projects/dev_server/**`: HTTP serving, SSE, runtime-report handling, rebuild scheduling, watcher, build loop, state and static files
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Caller and reachability claims rest on repository-wide text search (`src`, `crates`, `xtask`) plus call-graph reading, not compiler-checked dead-code analysis.

## What was inspected

Production files read in full:

- `src/projects/dev_server/mod.rs`
- `src/projects/dev_server/server.rs`
- `src/projects/dev_server/build_loop.rs`
- `src/projects/dev_server/state.rs`
- `src/projects/dev_server/http.rs`
- `src/projects/dev_server/sse.rs`
- `src/projects/dev_server/static_files.rs`
- `src/projects/dev_server/error_page.rs`
- `src/projects/dev_server/dev_client.rs` (including the embedded `RUNTIME_REPORT_CLIENT` script)
- `src/projects/dev_server/watch.rs`

Tests read as caller evidence only (not audited): the executor/worker fakes and input tests in `src/projects/dev_server/tests/build_loop_tests.rs` (around lines 280-460, 1100-1160, 1230-1275, 1795-1890, 1940-2000), the state setup in `tests/runtime_report_tests.rs` (lines 40-60, 180-200), and search hits across all files under `src/projects/dev_server/tests/`.

Context read but not audited: `src/compiler_frontend/ast/templates/styles/escape_html.rs` (lines 1-90), `src/compiler_frontend/compiler_messages/render/dev_server.rs` (lines 250-275), `src/projects/html_project/document_shell.rs` (header and imports), `src/compiler_frontend/paths/path_normalization.rs` (lines 1-40), `src/build_system/output/output_path.rs` (`parse_relative_path`, `parse_native_relative_path`, `has_invalid_portable_component_spelling`, `portable_spelling`), `InfrastructureFailure::development_server` in `src/compiler_frontend/compiler_messages/compiler_errors.rs`, `DevServerOptions` construction in `crates/moth-cli/src/cli.rs`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`.
- `docs/build-system-design.md`: opening authority text, `Architectural invariants`, `Command and tooling policies > dev` and `HTML project builder > Development entry-error reports`.
- `docs/compiler-data-layout-design.md`: `Tooling host isolation` (referenced by the build-system dev section as the owner of the worker contract).

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: row `projects.dev_server.static_files` (Correctness 2026-11 @72330758a). No Redundancy or Comments coverage exists for any dev server code.
- `docs/roadmap/completed_audits_log.md` and `docs/roadmap/audits/closed_audits/`: no dev server reports.
- `docs/roadmap/open-audit-findings.md`: only this run and AUD-0040 reference the area.
- `docs/bug-reports.md`: `Dev server snapshot containment checks and reads symlink targets by name` concerns capture containment races, not duplication. No overlap with the findings below.
- `docs/roadmap/roadmap.md` and `docs/roadmap/plans/`: no active plan touches the dev server.

## Findings

### AUD-0039-F01: Build state keeps a test-only diagnostics summary computed on every build

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - `last_build_messages_summary` has one production write (`build_loop.rs:567`) and no production reader (`state` is a private module); corrected the caller claim, since `format_compiler_messages` also has a direct test caller (`tests/error_page_tests.rs:65`) that the fix must rehome.

#### Evidence

- `src/projects/dev_server/state.rs:39` declares `BuildState::last_build_messages_summary`, initialised at `state.rs:53`.
- `src/projects/dev_server/build_loop.rs:567` is the only production write. Nothing in production reads it: no HTTP route, SSE event, terminal print or error page consults the field. Repository search finds reads only in `src/projects/dev_server/tests/build_loop_tests.rs` (for example lines 210, 719, 811, 1094, 1887, 2150) and a write in `tests/runtime_report_tests.rs:56`.
- Production computes the value on every cycle solely to store it:
  - `format_warning_titles` (`build_loop.rs:343-349`) has one caller, `build_loop.rs:498`.
  - The four-way `match` building `diagnostics_summary` (`build_loop.rs:496-513`).
  - The failure branch calls `error_page::format_compiler_messages` and appends the stop line (`build_loop.rs:524-528`). `format_compiler_messages` (`error_page.rs:193-202`) has no other production caller. Its direct test in `tests/error_page_tests.rs:65` would move or go with it.
  - The compiler-bug branch threads `details` into the same tuple slot (`build_loop.rs:545-556`).
- The terminal output a user sees comes from separate code: `print_diagnostic_reports` and the stop line in `server.rs:71-92` and `build_loop.rs:624-651`.

#### Counter-explanation tested

The field could be a debugging aid or a stable observation point that tests need. It is never printed or served, so it is not a debugging aid. It is a test oracle: tests use it to assert which diagnostics a cycle produced. Those facts are already observable through production outputs that the dev server owns (the failure page in `last_error_html`, the `BuildCycleReport` returned to callers, and the terminal print path). A test-only field in a production state struct also violates the testing rule that production code should not carry test scaffolding.

#### Violated contract or cost

`AGENTS.md`: "Does the code you're about to write need to exist at all?" and "Derive cheap secondary values rather than maintaining parallel state." Every build pays a terse render of the whole compilation result plus string joins, and the summary is a second rendering of diagnostics whose wording must be kept coherent with the real outputs. Changes to diagnostic presentation must update this unused path and its tests too. No speedup is claimed.

#### Root owner

`src/projects/dev_server/build_loop.rs` (`publish_build_outcome`) and `BuildState` in `state.rs`.

#### Suggested correction

Delete `last_build_messages_summary`, `format_warning_titles`, `format_compiler_messages` and the summary tuple slot. Move the tests that assert on the summary to the owning production observation (failure page HTML, `BuildCycleReport` fields or captured terminal output).

#### Fix scope and preserved invariants

Dev server only. Preserve the failure page, terminal output, publication ordering and last-known-good retention. Test changes are limited to rehoming assertions that read the deleted field.

#### Required validation

Targeted `cargo test` for `projects::dev_server`. Confirm by search that no remaining reader exists.

#### Linked findings

AUD-0039-F07 (duplicated cycle reporting in the same function family).

### AUD-0039-F02: The watcher reimplements the source-discovery hidden-directory rule twice

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the two watcher predicates differ only in the final-component flag source, and `relative_path_has_hidden_component` re-spells the `_` rule owned by `path_normalization.rs:13-37`.

#### Evidence

- `src/projects/dev_server/watch.rs:156-175` `path_enters_hidden_directory(path, root)` and `watch.rs:177-195` `path_enters_hidden_directory_for_metadata(path, root, is_directory)` have the same body: a lexical `strip_prefix` check, then the same check on the canonical path, both calling `relative_path_has_hidden_component`. The only difference is where the final-component flag comes from (`path.is_dir()` against a caller argument). The first is therefore `path_enters_hidden_directory_for_metadata(path, root, path.is_dir())`.
- `watch.rs:197-210` `relative_path_has_hidden_component` reimplements the `_` prefix rule inline (`name.starts_with('_')`).
- The source-discovery owner already publishes this rule. `src/compiler_frontend/paths/path_normalization.rs:13-19` `directory_name_is_hidden` says "Whether a directory name is hidden from source discovery by the `_` prefix". `path_normalization.rs:21-37` `path_has_hidden_component_below` applies it below a selected root with the same root exemption and canonical-ancestry rationale that `watch.rs:154-155` repeats in prose.
- Callers: `WatchTarget::matches` (`watch.rs:141`, notify events) and `collect_directory_fingerprints` (`watch.rs:542`, polling).

#### Counter-explanation tested

The watcher must also handle removed paths, which have no metadata, and must not treat a terminal file name such as `_helper.moth` as a hidden directory. `path_has_hidden_component_below` expects a directory path. That difference is expressible by passing the path itself when it is a directory and its parent otherwise, so it does not justify a second rule. The watcher's `_` rule is meant to match discovery. If discovery's hidden rule changed, the watcher would silently keep the old rule and rebuild on, or ignore, the wrong trees.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule" and "Look before you write. Don't re-implement what's a few files over." Two local copies plus a third owner elsewhere mean coordinated edits and a drift risk between what discovery compiles and what triggers a rebuild.

#### Root owner

`src/compiler_frontend/paths/path_normalization.rs` owns the rule. `src/projects/dev_server/watch.rs` is the consumer.

#### Suggested correction

Collapse the two watcher predicates into one. Have it call `directory_name_is_hidden` or `path_has_hidden_component_below` for the lexical and canonical checks, choosing the directory argument by whether the final component is known to be a directory.

#### Fix scope and preserved invariants

Watcher only. Preserve underscore-prefixed files staying watchable, the root exemption, canonical-alias rejection, and the removed-path behaviour, which ignores the final component.

#### Required validation

Targeted `cargo test` for `projects::dev_server::watch`.

#### Linked findings

AUD-0040-F01 (the doc comment on `path_enters_hidden_directory` is false).

#### Resolution 2026-12-03

Event and polling watches share one hidden-directory check and the source-discovery name predicate. The watch root, lexical-before-canonical checks, underscore-prefixed files and removal behavior retain their existing handling. Independent review confirmed equivalence and all 13 watcher tests passed, including the removed-path assertions.

### AUD-0039-F03: Dev error pages keep a private copy of the frontend HTML text escaper

- State: `closed`
- Resolution: Dev error page titles, details and discovery guidance use the shared HTML text writer. Pre-rendered diagnostic markup and dev script insertion stay in their existing contexts.
- Remediation verification: Independent review confirmed identical escaping of the five special characters, Unicode and whitespace. A rendered-page test asserts those bytes directly, and all 116 dev-server Rust tests passed.
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `error_page::escape_html` performs the same five replacements as `push_escaped_html_text`, which `document_shell.rs:9` already imports from the projects layer.

#### Evidence

- `src/projects/dev_server/error_page.rs:178-191` `escape_html` escapes `& < > " '` to `&amp; &lt; &gt; &quot; &#39;`. Callers: `error_page.rs:221`, `237`, `276`.
- `src/compiler_frontend/ast/templates/styles/escape_html.rs:33-52` `push_escaped_html_text` performs the same five replacements with the same entities. Its module header (`escape_html.rs:3-13`) says it is "the single allocation-free writer for the five HTML-sensitive bytes" and exists so that its consumers do not duplicate "the same five-byte escape loop".
- `src/projects/html_project/document_shell.rs:9` already imports `push_escaped_html_text` from the projects layer, so the dependency direction is established.
- Out of area: `src/compiler_frontend/compiler_messages/render/dev_server.rs:260-273` holds a third identical private `escape_html` for the dev diagnostic renderer.

#### Counter-explanation tested

Error pages are host presentation, not template output, so a separate escaper might protect a distinct contract. The output contract is identical: HTML text and attribute-value escaping of the same five characters. No dev-specific escaping, such as terminal controls, is involved. Terminal escaping is separate (`http.rs:494-507`) and is not part of this finding. A local copy can also drift. For example, a later change to the canonical writer for attribute safety would not reach dev pages.

#### Violated contract or cost

`AGENTS.md`: "Reuse existing utilities." The canonical owner states it exists to prevent this exact duplication. Two of the three copies render the same failure page.

#### Root owner

`src/compiler_frontend/ast/templates/styles/escape_html.rs` (`push_escaped_html_text`).

#### Suggested correction

Replace `error_page::escape_html` with `push_escaped_html_text`. Route the copy in `compiler_messages/render/dev_server.rs` to the same writer in a separately scoped change, since it lies outside this area.

#### Fix scope and preserved invariants

Byte-identical escaped output for all error-page titles, details and stop lines.

#### Required validation

Targeted `cargo test` for `projects::dev_server::error_page` and the dev diagnostic renderer tests if the out-of-area copy is included.

#### Linked findings

None.

### AUD-0039-F04: Published HTML entries are revalidated against the live filesystem after snapshot capture

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - capture already proves containment and file-ness and `parse_native_relative_path` already rejects the lexical cases, so `is_known_entry` adds only the `.html` test plus a live-disk re-read; corrected the test claim, since `is_known_entry` has direct tests (`tests/static_files_tests.rs:51`, `62`, `113`) that the fix must rehome.

#### Evidence

- `src/projects/dev_server/build_loop.rs:771-858` `capture_served_artifacts` publishes only keys whose canonical file or symlink target lies inside the canonical output root.
- `src/projects/dev_server/static_files.rs:96-114` `validated_html_entries` maps each captured key through `parse_native_relative_path(..).portable_spelling()`. That function (`src/build_system/output/output_path.rs:225-249`, `91-122`, `186-193`) already rejects empty strings, empty, `.` and `..` segments, backslashes and control characters including NUL.
- It then calls `is_known_entry` (`static_files.rs:73-94`) on the result. `is_known_entry` repeats the same lexical rejections (`'\\'`, `'\0'`, empty, `.` and `..` segments), rebuilds the path, canonicalises the output root again for every key, canonicalises the page and checks `page.is_file()` on disk.
- `is_known_entry` is `pub` but has one production caller (`static_files.rs:110`). Its direct tests (`tests/static_files_tests.rs:51`, `62`, `113`) would need rehoming onto `validated_html_entries`.
- The only check `is_known_entry` adds that the capture and `parse_native_relative_path` have not already established is the `.html` extension test.

#### Counter-explanation tested

A second containment check could look like defence in depth for an untrusted boundary. It does not add safety. It re-reads the live output directory after capture, so it can only disagree with the published snapshot when the directory changed in between. In that case it publishes an entry set that describes a different disk state from the bytes being served. The snapshot is the authority the HTTP path serves (`build-system-design.md`: HTTP captures metadata and bytes "from the same immutable snapshot"). Entry membership should be derived from it, not from disk.

#### Violated contract or cost

`AGENTS.md`: "Keep one owner for each fact and rule". Here containment is proven once by capture and re-derived from the filesystem. Each HTML key costs a repeated filesystem walk (one root canonicalisation, one page canonicalisation and one metadata call per key, under no lock). No speedup is claimed.

#### Root owner

Snapshot capture in `build_loop.rs` owns containment. `static_files::validated_html_entries` should only filter snapshot keys.

#### Suggested correction

Derive the entry set from snapshot keys by `parse_native_relative_path` plus the `.html` extension test, and delete `is_known_entry`.

#### Fix scope and preserved invariants

Preserve that reports are accepted only for exact `.html` output pages present in the published generation, and that unrepresentable names are excluded.

#### Required validation

Targeted `cargo test` for `projects::dev_server` runtime-report and build-loop tests.

#### Linked findings

The bug-report entry `Dev server snapshot containment checks and reads symlink targets by name` covers capture-side races. A capture fix keeps this finding valid.

### AUD-0039-F05: Runtime-report protocol limits and titles are maintained separately in Rust and the injected client

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - the limits and titles are spelled separately in `http.rs:28`, `465-487`, `510-514` and `dev_client.rs:53-57`, `107-119`; corrected the test-link wording, since tests pin each side with its own values but no test links the two.

#### Evidence

- Server validator: `src/projects/dev_server/http.rs:28` (`MAX_REPORT_BODY_BYTES = 16 * 1024`) and `http.rs:465-487`, which uses literal limits (invocation `<= 64`, entry `<= 1024`, message `<= 4096`, source file `<= 1024`).
- Injected client: `src/projects/dev_server/dev_client.rs:107` (`text(metadata.entry, 1024)`, `text(message, 4096)`), `dev_client.rs:111` (`text(file, 1024)`) and `dev_client.rs:119` (`> 16384`) repeat the same numbers as JavaScript literals.
- Category titles are spelled twice: `http.rs:510-514` (`"Entry Error"`, `"Assertion Failure"`, `"Unexpected Startup Fault"`) and `dev_client.rs:53-57`.
- `dev_client_snippet` already serialises a `metadata` object from Rust into the script (`dev_client.rs:23-32`), so a channel for passing server-owned values exists.

#### Counter-explanation tested

The server must validate untrusted input independently, so a client-side bound cannot replace it. That is true, but the finding is about the source of the numbers, not the existence of two checks. If the server limit is tightened and the client literal is not, the client sends bodies the server rejects with 400. The client swallows fetch failures (`dev_client.rs:125-127`), so the terminal report is lost silently. That contradicts the build-system rule to "Report in the affected browser and the server terminal".

#### Violated contract or cost

One protocol fact has two unconnected owners. A change requires coordinated edits across a Rust constant table and an embedded JavaScript string, with no compiler or test link between them. Tests pin each side separately (`tests/dev_client_tests.rs:175-179` and the title checks at `127` and `153` for the client, `tests/runtime_report_tests.rs:471-487`, `519` and `695-699` for the server), but none ties one side's value to the other's.

#### Root owner

`src/projects/dev_server/http.rs` (protocol validation) owns the limits. `dev_client.rs` consumes them.

#### Suggested correction

Name the limits once as Rust constants and pass them, and the category titles, to the client through the existing `metadata` JSON.

#### Fix scope and preserved invariants

Preserve the exact wire protocol, bounds and displayed titles.

#### Required validation

Targeted `cargo test` for `projects::dev_server` dev-client and runtime-report tests.

#### Linked findings

None.

### AUD-0039-F06: Static request handling carries duplicated and unreachable branches

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction (2026-12, independent verifier) - the duplicated fallback page, duplicated HTML predicate, unreachable redirect arm, constant redirect status and unreachable route-helper branches are as described (an all-slash path other than `/` fails `decode_request_path` as an empty segment); corrected the `resolve_relative_path` caller lines.

#### Evidence

In `src/projects/dev_server/http.rs` (`prepare_static_response`):

- The failed-build page fallback (`last_error_html.clone().unwrap_or_else(|| render_runtime_error_page("Build Failed", "The latest build failed, but no diagnostics were stored.", ..))`) is written twice, at `http.rs:601-611` and `http.rs:650-660`.
- The "is this response HTML" predicate `resolved_kind == PageHtml || is_html_content_type(content_type)` is written at `http.rs:675-676` and again inside `should_serve_failed_build_html` (`http.rs:710-718`).
- `ResolvedRequest::Redirect` returns early at `http.rs:597-599`, so the later arm at `http.rs:638-644`, which answers 500, is unreachable.
- `PreparedResponse::Redirect` stores a `status_line` (`http.rs:168-171`), but its only constructor always sets `"302 FOUND"` (`http.rs:187-193`, whose doc says every redirect uses the same status).

In `src/projects/dev_server/static_files.rs`:

- `page_base_from_index_alias` special-cases `"/index.html"` (`static_files.rs:370-372`), which the following `strip_suffix` plus empty check already maps to `"/"` (`static_files.rs:374-377`).
- `page_base_from_request_path` (`static_files.rs:382-393`) handles `"/"` and an empty trimmed path. Its only caller (`static_files.rs:332`) runs after `"/"` has returned (`static_files.rs:273`). `decode_request_path` rejects any all-slash path other than `"/"` as an empty segment (`static_files.rs:178`), so both branches are unreachable.
- `directory_url` (`static_files.rs:448-454`) is identical to `site_local_canonical_page_url(page_base, PageUrlStyle::TrailingSlash)` (`static_files.rs:426-435`).
- `resolve_relative_path` returns `Result<PathBuf, ResolvedRequest>`, but its error is always `InvalidPath` and every caller discards it (`Err(_)` or `.ok()`/`let ... else`, at `static_files.rs:86`, `277`, `291`, `334` and through `resolve_request_file_path` at `366`, whose own caller at `318` discards it again). Its final `starts_with(output_dir)` check (`static_files.rs:480-483`) cannot fail after joining only `Component::Normal` parts.

#### Counter-explanation tested

These spots might be intentional defensive code at a security boundary, which the Correctness audit `projects.dev_server.static_files` covered. The traversal defence is the `Component::Normal` filter and the decoder's segment checks. Those stay. The deleted branches cannot run and add no protection. The duplicated fallback and predicate are not protective at all: the two copies must stay in agreement for failed-build HTML replacement to remain consistent. Each item is small. They are grouped because they share one owner and one fix pass.

#### Violated contract or cost

`AGENTS.md`: "Remove ... dead code". "Centralise repeated ... construction". The failed-build page text and HTML classification are duplicated policy. Unreachable arms suggest behaviour, such as a 500 for redirects, that cannot happen.

#### Root owner

`src/projects/dev_server/http.rs` (`prepare_static_response`) and `src/projects/dev_server/static_files.rs` (route helpers).

#### Suggested correction

Build the failed-build page once and classify HTML once. Match `ResolvedRequest` in one place. Drop the constant redirect status field. Delete the unreachable route-helper branches and reuse `site_local_canonical_page_url` for the directory URL. Give `resolve_relative_path` an `Option` or unit error.

#### Fix scope and preserved invariants

Preserve every response status, body, redirect location and the traversal rejections that the static-files Correctness row records.

#### Required validation

Targeted `cargo test` for `projects::dev_server` static-files and HTTP tests.

#### Linked findings

AUD-0040-F04 (missing contract on `resolve_request_with_file_exists`).

#### Partial resolution 2026-12-03

The HTTP response path now handles redirects once and shares the failed-build
page and HTML decision. Wire statuses, locations, response bodies, headers
and generation handling retain their existing behavior. Independent source
review and all 14 owning response tests passed. The remaining work is the
static route-helper duplication and relative-path result shape.

### AUD-0039-F07: Initial-build and rebuild cycle reporting are duplicated

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `server.rs:71-100` and `build_loop.rs:624-659` repeat the same post-cycle sequence (frozen warnings, output warnings, stop line, timing) with different status wording.

#### Evidence

- `src/projects/dev_server/server.rs:71-100` prints a `BuildCycleReport` after the initial build. On success it calls `print_diagnostic_reports` and prints output warnings. On failure it prints `discovery_stops.stop_line()`. Under `timers` it calls `render_command_timing_summary`.
- `src/projects/dev_server/build_loop.rs:624-659` repeats the same sequence after each rebuild. Only the status-line wording differs ("Initial dev build ..." against "Dev build #N ...").

#### Counter-explanation tested

The initial build needs different status wording, and the startup report must be dropped before the server runs (`server.rs:101-103`). Both can be kept by passing the wording, or an initial-build marker, to one reporting function that takes the report by value or reference. The duplicated part is the policy for what follows a cycle (frozen warnings, output warnings, stop line, timing), and that must stay identical between the two paths.

#### Violated contract or cost

Coordinated edits: any change to cycle reporting, such as a new report field, must be made twice, and the two copies have already diverged in wording.

#### Root owner

`src/projects/dev_server/build_loop.rs`, which produces `BuildCycleReport`.

#### Suggested correction

Add one `print_build_cycle_report` next to `BuildCycleReport` and call it from both sites.

#### Fix scope and preserved invariants

Preserve terminal output and the early drop of the startup report.

#### Required validation

Targeted `cargo check` with and without the `timers` feature, plus `projects::dev_server` tests.

#### Linked findings

AUD-0039-F01.

### AUD-0039-F08: `served_artifacts_version` mirrors `last_build_version` at its only production read

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - the only production read (`http.rs:699`) sits behind the failed-build HTML return, so `last_build_ok` is true there and both counters were last set together by a successful publication (`build_loop.rs:565`, `581`).

#### Evidence

- `src/projects/dev_server/state.rs:37` declares `served_artifacts_version`. It is set only at `build_loop.rs:581`, together with `last_build_version = version` (`build_loop.rs:565`) and only when `build_ok`.
- Its only production read is `http.rs:699`, inside the HTML injection branch. That branch requires an HTML response (`http.rs:675-676`). Every HTML response with `!last_build_ok` has already returned the failure page through `should_serve_failed_build_html` (`http.rs:650-660`), so `last_build_ok` is true at the read. The last publication was then a success, which set both fields to the same `version`. Both start at 0.
- Remaining readers are tests (`build_loop_tests.rs:1803`, `1850`, `1886`, `runtime_report_tests.rs:53`, `191-192`).

#### Counter-explanation tested

A separate snapshot-generation field could make the injection site explicit and stay correct if failed builds ever served snapshot HTML. The build-system design fixes the opposite policy: "On failed builds, all HTML responses ... use the current failure page and failed build version". As long as that contract holds, the two values cannot differ at the read. The field is parallel state that every success publication must keep in step.

#### Violated contract or cost

`AGENTS.md`: "Derive cheap secondary values rather than maintaining parallel state." Readers must work out why two generation counters exist, and tests assert on the mirror.

#### Root owner

`BuildState` in `state.rs`, published by `build_loop.rs`.

#### Suggested correction

Delete `served_artifacts_version` and use `last_build_version` at the injection site. If the field is kept, record the distinction it is meant to protect.

#### Fix scope and preserved invariants

Preserve the generation carried by served pages and failure pages, and stale-report rejection.

#### Required validation

Targeted `cargo test` for `projects::dev_server`.

#### Linked findings

AUD-0040-F05 (the generation fields are undocumented).

### AUD-0039-F09: Dev host path and failure helpers are duplicated or only forward

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - `dev_server_project_root` duplicates `resolve_dev_runtime_paths`' root rule, `canonical_output_dir` equals `canonical_if_exists`, the canonical-parent fallback repeats three times in `watch.rs`, and `dev_server_error` only forwards from `build_loop.rs` for four `server.rs` callers.

#### Evidence

- Project-root derivation (directory as itself, otherwise its parent, otherwise `"."`) is written twice: `server.rs:172-179` inside `resolve_dev_runtime_paths`, and `build_loop.rs:756-765` `dev_server_project_root`, called once at `build_loop.rs:469`.
- "Canonicalise, else keep the original" is written twice: `build_loop.rs:750-754` `canonical_output_dir` and `watch.rs:614-616` `canonical_if_exists`.
- "Canonical parent, else `"."`" is repeated three times in `watch.rs` (`49-52`, `80-83`, `101-104`).
- `build_loop.rs:900-903` `dev_server_error(path, msg)` only forwards to `InfrastructureFailure::development_server(path, msg.into())` (`compiler_errors.rs:291`). It lives in `build_loop.rs` but all four callers are in `server.rs` (`107`, `197`, `217`, `228`), and it converts through an intermediate `String` before the constructor's `Box<str>`.

#### Counter-explanation tested

Each copy is small, and named helpers can aid reading. The duplicated helpers are not differently named views of different rules. They compute the same values for the same paths in sibling files, so a change to project-root resolution, for example for symlinked roots, must be made in two places. The forwarder adds a navigation step and a misplaced owner (`build_loop.rs`) without adding context.

#### Violated contract or cost

`AGENTS.md`: "Avoid ... forwarding helpers" and "Share only identical behaviour with a clear owner." These are low-cost but real coordinated edits.

#### Root owner

`server.rs` for project-root resolution and host failures. `watch.rs` for path canonicalisation.

#### Suggested correction

Keep one project-root helper and one canonical-or-original helper in their natural owner. Call `InfrastructureFailure::development_server` directly from `server.rs`.

#### Fix scope and preserved invariants

Preserve the resolved paths and the failure kind, stage and message.

#### Required validation

Targeted `cargo test` for `projects::dev_server`.

#### Linked findings

None.

## Checked and clean

- `DevBuildExecutor` and `DevBuildWorker` traits: each has a production implementation and test fakes (`FakeExecutor`, `RecordingProjectExecutor` in `build_loop_tests.rs`), so they are not single-implementation abstractions.
- `DevBuildRequest` owning a cloned `BuildConfigInputSet` and a constant `WriteMode::SkipUnchanged`: this looked like a round-trip of executor-owned data, but `docs/compiler-data-layout-design.md` (`Tooling host isolation > Dev server and future LSP`) specifies an owned immutable request that contains "an owned `BuildConfigInputSet`, and the resolved output root and write policy". Retained as a deliberate isolation contract.
- `ProjectBuildExecutor`'s manual `Clone` could be derived, but this is cosmetic and not filed.
- `catch_unwind` worker boundary, `BuildOutcome`/`BuildOutcomeKind`, `failed_build_outcome` and `finish_build_failure`: each failure path has distinct finalisation (`finish_output(Err)` against a direct return) with no duplicated policy.
- `capture_served_artifacts` and `symlink_target_containment_unverifiable`: one owner for snapshot capture, with no parallel capture path.
- Snapshot publication under one lock (`build_loop.rs:561-586`) and HTTP capture under the same lock (`http.rs:84-134`): this matches the build-system contract, with no parallel publication state apart from F08.
- `sse.rs`: one broadcast path, one registration path, wakes without payloads, coalescing through a bounded channel. No duplication.
- `RuntimeReports` and `RuntimeReportKey` and the deduplication in `handle_runtime_report`: one ledger with a clear lock order (build state, then reports).
- `JsonObject`, `deserialize_report_code` and `deserialize_report_source`: they enforce wire-shape rules (objects only, present null rejected) that serde derive alone does not.
- HTTP header parsing (`parse_request`, `read_header_line`): a single implementation with bounded limits.
- `watch.rs` notify and polling backends: separate backends with distinct mechanisms sharing `signal_change` and `WatchScope::watches_path` or `should_ignore_path`. `WatchBackend::Manual` is test-only and cfg-gated.
- `fingerprint_from_modified` and `fingerprint_timestamp_error`: small, justified by the documented test-injection seam.
- `render_compiler_bug_page`: a single-use wrapper that names a distinct page kind. Retained.
- `dev_client.rs` `script_string` against the metadata serialisation: both use JSON with `<` escaping. This is a two-line repetition and not filed.
- `DevServerOptions::with_inputs` and its `Default`: used by `crates/moth-cli/src/cli.rs`.

## Limitations

- No builds, tests or dead-code lints were run, so unreachability claims rely on reading control flow and repository-wide search.
- Test files were read only as caller evidence. Test-side duplication was not audited.
- The out-of-area escaper copy in `src/compiler_frontend/compiler_messages/render/dev_server.rs` is cited as context only.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: every cited production line in `state.rs`, `build_loop.rs`, `server.rs`, `http.rs`, `static_files.rs`, `watch.rs`, `error_page.rs` and `dev_client.rs`; the canonical owners `path_normalization.rs` and `escape_html.rs`; test references for each "unused" or "no test" claim under `src/projects/dev_server/tests/`; `docs/bug-reports.md` (the symlink-containment entry does not overlap) and the roadmap for active dev-server plans (none).
- Result: 5 confirmed (F02, F03, F07, F08, F09), 4 confirmed with correction (F01, F04, F05, F06), 0 rejected. All nine remain open candidates.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.
