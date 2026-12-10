# AUD-0040: Dev server comments

- State: `complete`
- Kind: `Comments`
- Area: `projects.dev_server` - `src/projects/dev_server/**`: HTTP serving, SSE, runtime-report handling, rebuild scheduling, watcher, build loop, state and static files
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Comment accuracy was checked against the code at this revision and against the routed build-system and data-layout contracts.

## What was inspected

Every comment, doc comment and module header in these production files, read in full:

- `src/projects/dev_server/mod.rs`
- `src/projects/dev_server/server.rs`
- `src/projects/dev_server/build_loop.rs`
- `src/projects/dev_server/state.rs`
- `src/projects/dev_server/http.rs`
- `src/projects/dev_server/sse.rs`
- `src/projects/dev_server/static_files.rs`
- `src/projects/dev_server/error_page.rs`
- `src/projects/dev_server/dev_client.rs` (including comments inside the embedded `RUNTIME_REPORT_CLIENT` script)
- `src/projects/dev_server/watch.rs`

Tests were used only as caller evidence (`src/projects/dev_server/tests/`). Their comments were not audited.

Context read but not audited: `src/compiler_frontend/paths/path_normalization.rs` (lines 1-40), `src/build_system/output/output_path.rs` (relative-path parsing), `src/build_system/build.rs` comments on bootstrap input carriage (around lines 1851 and 2260-2264), `crates/moth-cli/src/cli.rs` (`DevServerOptions` construction).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full, in particular `Comments as reading landmarks` and `Code style and organisation`).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`.
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`.
- `docs/build-system-design.md`: opening authority text, `Architectural invariants`, `Command and tooling policies > dev` and `HTML project builder > Development entry-error reports`.
- `docs/compiler-data-layout-design.md`: `Tooling host isolation`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: only `projects.dev_server.static_files` (Correctness 2026-11). No previous Comments coverage.
- `docs/roadmap/completed_audits_log.md`, `docs/roadmap/audits/closed_audits/`: no dev server reports.
- `docs/roadmap/open-audit-findings.md`: only this run and AUD-0039 reference the area.
- `docs/bug-reports.md`: the dev server symlink-capture entry concerns behaviour, not comments.
- No active roadmap plan touches the dev server.

## Findings

### AUD-0040-F01: The hidden-directory predicate's doc comment describes behaviour the code does not have

- State: `closed`
- Resolution: Documented the existing-directory test on the final path component and the extra rebuild a removal may cause.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the doc at `watch.rs:148-155` claims an extension heuristic while the code uses `path.is_dir()` and the inline comment at `:157-159` states the real trade-off.

#### Evidence

`src/projects/dev_server/watch.rs:148-155`, the doc on `path_enters_hidden_directory`:

> Deleted paths have no metadata, so an extensionless spelling is treated as a directory for the final component.

The code (`watch.rs:160`) is `let include_final = path.is_dir();`. No extension is inspected anywhere in the function or in `relative_path_has_hidden_component` (`watch.rs:197-210`). A deleted path returns `false` from `is_dir()`, so its final component is **not** checked. The inline comment in the same function (`watch.rs:157-159`) states that correctly: "Ignoring the terminal component in that case can cause an extra rebuild for a removed hidden directory". The doc and the inline comment contradict each other, and the doc is the false one.

#### Counter-explanation tested

The doc could describe an intended rule that tests rely on. Neither the code nor the sibling `path_enters_hidden_directory_for_metadata` implements an extension heuristic. The inline comment documents the current trade-off (an extra rebuild rather than admitting hidden content), so the doc is a leftover from an earlier design.

#### Violated contract or cost

Style guide: "Keep comments aligned with the current design ... Remove stale comments." A maintainer who trusts the doc would expect deletes of extensionless `_` paths, such as `_drafts`, to be filtered. They might then "fix" a test or add filtering elsewhere for behaviour that does not exist.

#### Root owner

`src/projects/dev_server/watch.rs`.

#### Suggested correction

Replace the doc sentence with the actual rule: the final component is checked only when the path currently exists as a directory, so removals of hidden directories may cause an extra rebuild. Keep one statement of that rule rather than both the doc and the inline comment.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read against `watch.rs:156-175`. No test change.

#### Linked findings

AUD-0039-F02 (the predicate duplicates the source-discovery rule, so a consolidation would rewrite this doc).

### AUD-0040-F02: The module map omits `static_files`, misplaces report deduplication and does not state the publication flow

- State: `closed`
- Resolution: Documented request routing, HTTP report deduplication, worker isolation and snapshot publication.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `mod.rs:3-10` omits `static_files` and attributes deduplication to `state`, which only declares `RuntimeReports`/`RuntimeReportKey`; the dedup, bound and stale reset run in `http.rs:430-456`.

#### Evidence

`src/projects/dev_server/mod.rs:3-10` lists the roles of `server`, `build_loop`, `watch`, `http`, `sse`, `error_page`, `dev_client` and `state`:

- `static_files` (`mod.rs:19`) is missing. It owns the request URL boundary (percent decoding, traversal rejection), page and asset resolution, redirects, MIME mapping, the published HTML entry set and dev-client injection (`static_files.rs:1-6`). It is one of the largest production files in the module.
- "Runtime report deduplication lives in `state`" (`mod.rs:9`). `state.rs` only declares the ledger types (`RuntimeReports`, `RuntimeReportKey`, `state.rs:58-71`). The deduplication, bounding and stale-build reset are performed in `http.rs:430-456` (`handle_runtime_report`).
- The map does not state the module's main data flow and invariant, which is the reason the files are split this way. A fresh worker builds and writes outputs with no host lock. The host captures an immutable artifact snapshot outside the lock and publishes it together with its metadata under one lock. HTTP captures metadata and bytes from that snapshot under the lock and sends after releasing it. SSE announces the published generation (`build-system-design.md`, `Development entry-error reports`). Each file comments its own slice, but no entry point ties them together.

#### Counter-explanation tested

The `mod.rs` header might be meant as a short index, with details in each file. The style guide asks for more: "A reader should understand the module's responsibilities and important files by opening `mod.rs` first. Its documentation should explain structure and data flow". A missing file and a wrong owner fail even the short-index reading.

#### Violated contract or cost

A reader looking for request-path safety or the entry set will not find `static_files` from the map. A reader changing deduplication will look in `state.rs` and find only types. Without the publication flow, a new contributor can easily introduce a second read of disk or of state outside the snapshot boundary.

#### Root owner

`src/projects/dev_server/mod.rs`.

#### Suggested correction

Add `static_files` to the map and attribute deduplication to `http`, with `state` holding the ledger. Add a short data-flow paragraph covering worker, snapshot capture, one-lock publication, HTTP capture and SSE generation, and point to the build-system and data-layout sections for the contract.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read against the module tree and `http.rs:416-462`.

#### Linked findings

None.

### AUD-0040-F03: Build publication relies on a single publisher, which no comment states

- State: `closed`
- Resolution: Documented initial publication, sole ownership of later publications and the two lock acquisitions around rendering.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `publish_build_outcome` reads the next version and origin under one lock and publishes under a second; the only production callers are the initial build and the single watch thread spawned afterwards, and no comment records that precondition.

#### Evidence

- `src/projects/dev_server/build_loop.rs:470-479` (`publish_build_outcome`) locks `build_state`, reads `last_build_version.saturating_add(1)` and the current origin, then releases the lock.
- `build_loop.rs:482-557` renders the failure or compiler-bug page with that version and origin outside the lock.
- `build_loop.rs:561-586` re-locks and stores `last_build_version = version` along with the new snapshot.
- The version and origin are therefore computed under one lock and published under another. That is correct only because exactly one thread ever publishes. `server.rs:62-103` finishes the initial build before `server.rs:132-141` spawns the single watch thread, and HTTP handlers never write `build_state` (`http.rs:416-429` only reads). No comment at `publish_build_outcome`, at `BuildState` or at the `build_state` mutex (`state.rs:123-124`, "Publication boundary: immutable artifact and metadata snapshots switch together") records that invariant.

#### Counter-explanation tested

The split might be self-evidently safe. It is not evident locally: the function takes `&Arc<DevServerState>`, which suggests shared callers. Tests do call `run_single_build_cycle` from several threads in some scenarios. The design deliberately keeps page rendering outside the lock ("Compilation, output writing, finalization and report freezing run without a `DevServerState` lock"), which is exactly why the two-phase shape exists. Both the reason for it and its precondition are missing.

#### Violated contract or cost

Style guide: explain "non-obvious ordering or control flow, invariants". A future second publisher, such as a manual rebuild endpoint or an LSP-triggered build (the data-layout doc anticipates a second long-lived host), would race. Two builds could publish the same version, and a stale failure page could carry an origin that has since changed. Nothing warns against it.

#### Root owner

`src/projects/dev_server/build_loop.rs` (`publish_build_outcome`).

#### Suggested correction

Add a landmark comment at the version read. It should say that the build loop is the sole publisher, that the version and origin are read early so the failure page can be rendered without holding the lock, and that the second lock publishes atomically.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Confirm by reading `server.rs` that there is no other production caller of `run_single_build_cycle` or `publish_build_outcome`.

#### Linked findings

None.

### AUD-0040-F04: The routing doc sits on a test-only wrapper, leaving the production resolver's existence contract undocumented

- State: `closed`
- Resolution: Moved the routing contract to the production resolver and documented snapshot-backed existence checks.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the routing doc sits on the `#[cfg(test)]` `resolve_request` wrapper, while production `resolve_request_with_file_exists` is undocumented and its sole caller (`http.rs:585-596`) answers `file_exists` from `served_artifacts`.

#### Evidence

- `src/projects/dev_server/static_files.rs:235-239` documents the routing policy ("decodes the raw site-local request path once, applies strict path sanitization, exact-file asset lookup, and page canonicalization ... page routes and assets must remain separate"). It is attached to `resolve_request` (`static_files.rs:240-256`), which is `#[cfg(test)]` and checks existence with `path.is_file()` on the live disk.
- The production entry point `resolve_request_with_file_exists` (`static_files.rs:258-265`) has no doc. Its `file_exists` parameter is the key contract: the only production caller (`http.rs:585-596`) passes a closure that tests membership in `build_state.served_artifacts`, so every routing decision (redirect versus page versus asset versus not-found) is made against the published snapshot under the publication lock, never against disk.

#### Counter-explanation tested

The production function might be self-describing through its parameter name. `file_exists` invites a disk check, which is exactly what the test wrapper passes. Routing against live disk would let the response metadata and bytes come from different generations. That would break the build-system rule that HTTP captures metadata and response bytes "from the same immutable snapshot".

#### Violated contract or cost

Style guide: comments should explain "wider ownership, downstream consumers ... invariants". A maintainer adding a second production caller could reasonably pass `Path::is_file`, copying the documented function, and reintroduce a cross-generation read.

#### Root owner

`src/projects/dev_server/static_files.rs`.

#### Suggested correction

Move the routing doc to `resolve_request_with_file_exists`. State that `file_exists` must answer from the published artifact snapshot in production, and leave a one-line note on the test wrapper.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read against `http.rs:580-596`.

#### Linked findings

AUD-0039-F06.

### AUD-0040-F05: `BuildState` does not explain its latest-attempt and last-known-good split

- State: `closed`
- Resolution: Documented the latest-attempt status and version alongside the retained successful output metadata and artifact generation.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `BuildState` has no struct doc and the generation, output-root and status fields have no docs separating latest-attempt from last-known-good state.

#### Evidence

`src/projects/dev_server/state.rs:26-40`:

- `last_build_version` (`state.rs:30`) has no doc. It is the latest attempt, failures included. SSE announces it (`sse.rs:49-55`), failure pages carry it (`build_loop.rs:529-535`, `554`) and stale-report rejection compares against it (`http.rs:421-422`).
- `served_artifacts_version` (`state.rs:37`) has no doc of its own. The doc on `served_artifacts` (`state.rs:33`, "published with this last-known-good build version") refers to it only implicitly. It changes only on success (`build_loop.rs:581`).
- `output_dir` (`state.rs:32`) has no doc. It starts as the command-chosen fallback (`server.rs:180-187`) and is replaced by the validated output plan root on the first success (`build_loop.rs:574-576`), but failures keep the old value (`build_loop.rs:583`).
- `last_build_ok`, `last_error_html`, `entry_page_rel`, `html_site_config` and `last_build_messages_summary` have no docs either. The struct has no doc saying which fields describe the latest attempt and which describe the retained last-known-good generation.

#### Counter-explanation tested

Field names alone might suffice. They do not show the central rule from the build-system and data-layout docs: a failed build publishes its failure page and version while the snapshot, entry set, site config and output root stay at the last good generation. Two `u64` generation fields with near-identical names and no docs are the place a reader is most likely to pick the wrong one. Choosing the snapshot generation for SSE or stale checks would break the reload handshake.

#### Violated contract or cost

Comments checklist: a reader should be able to tell "whether fields are authoritative, derived, cached or aligned with another store". Here the alignment between the two generation counters and their consumers cannot be recovered without tracing `build_loop.rs`, `http.rs` and `sse.rs`.

#### Root owner

`src/projects/dev_server/state.rs`.

#### Suggested correction

Add a short struct doc that splits latest-attempt fields from last-known-good fields, and one-line docs on the two generation fields naming their consumers.

#### Fix scope and preserved invariants

Comment-only. If AUD-0039-F08 deletes `served_artifacts_version`, document the remaining split instead.

#### Required validation

Read against `build_loop.rs:561-586`, `http.rs:416-429`, `http.rs:699` and `sse.rs:49-55`.

#### Linked findings

AUD-0039-F01, AUD-0039-F08.

### AUD-0040-F06: The rebuild limit comment names the wrong mechanism and omits that changes made during a pause are absorbed

- State: `closed`
- Resolution: Named watch revisions as the rebuild trigger and documented how the scheduler consumes revisions after a capped run.
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - `run_builds_until_stable` compares watch revisions, fingerprints exist only in the polling backend, and `build_loop.rs:708` silently absorbs revisions accumulated during a capped run.

#### Evidence

- `src/projects/dev_server/build_loop.rs:603-606`: "Maximum consecutive rebuilds before the loop stops ... the fingerprint check would trigger indefinitely without this limit."
- `run_builds_until_stable` compares watch revisions (`build_loop.rs:617`, `662`), not fingerprints. Fingerprints exist only in the polling fallback (`watch.rs:394-433`). With the default notify backend (`watch.rs:243-249`) no fingerprint check exists.
- After the limit is hit, `run_watch_build_loop` sets `last_seen_revision = watch_session.current_revision().max(seen_revision)` (`build_loop.rs:708`). Revisions accumulated during the capped run are absorbed, so the server waits for the next change rather than stopping. No comment explains this. The terminal message says "pausing rebuild loop" (`build_loop.rs:670`), which matches the code better than the constant's doc.

#### Counter-explanation tested

"Fingerprint" could be read loosely as "change detection". The watch module uses the word only for the polling backend's `FileFingerprint` (`watch.rs:212-216`), so the comment points readers at the wrong subsystem. The absorption at `build_loop.rs:708` is the behaviour a maintainer most needs when diagnosing "my edit during a rebuild storm was ignored". It is not recoverable from either function alone.

#### Violated contract or cost

Style guide: explain "failure conditions, fallbacks" and use current names. A stale mechanism name sends debugging to `collect_fingerprints`, and a missing landmark at line 708 hides a deliberate drop of pending changes.

#### Root owner

`src/projects/dev_server/build_loop.rs`.

#### Suggested correction

Reword the constant doc in terms of watch revisions advancing during builds. Add a landmark at `build_loop.rs:708` saying that pending revisions are treated as seen, so a capped run waits for a fresh change.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read against `build_loop.rs:608-717`.

#### Linked findings

None.

### AUD-0040-F07: Repeated narration beside self-describing `expect` calls

- State: `rejected`
- Kind: `Comments`
- Verification: rejected (2026-12, independent verifier) - the style guide (`No user-input panics`) requires every invariant-backed `expect` to carry a locally evident reason *and a comment as to why*; the three comments at `http.rs:500`, `523`, `533` satisfy that rule, so deleting them would contradict the owning standard, and the remaining cost is preference-level.

#### Evidence

`src/projects/dev_server/http.rs:500`, `523` and `533` each carry `// Formatting into a String cannot fail.` immediately above a `write!(..).expect("writing to String cannot fail")` whose message states the same reason.

#### Counter-explanation tested

The style guide asks for a reason beside every invariant-backed `expect`. The `expect` message already gives that reason in place, so the comment repeats it three times without adding a fact.

#### Violated contract or cost

Style guide: "Do not narrate syntax, repeat a descriptive name or paraphrase a clear signature." This is low-cost noise.

#### Root owner

`src/projects/dev_server/http.rs`.

#### Suggested correction

Delete the three comments and keep the `expect` messages.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

None beyond reading.

#### Linked findings

None.

## Checked and clean

- `mod.rs:26-27` (narrow test re-export rationale) and `mod.rs:36-39` (`DevServerOptions.inputs` carried onto bootstrap state). Both match `build.rs` bootstrap input carriage and the executor request flow.
- `server.rs`: the `run_dev_server` flow, the comment that dropping the startup report releases its identity context (`server.rs:101-102`), the watch thread and accept loop landmarks, and the output-root fallback comment (`server.rs:180-182`), which matches `build_once`'s use of the plan root.
- `build_loop.rs`: `DevBuildRequest`, `DevBuildWorker::build` and `ProjectBuildExecutor` docs. The `catch_unwind` safety comment (`build_loop.rs:385-387`) is consistent with `compiler-data-layout-design.md` `Tooling host isolation`: the factory clone shares only immutable `Arc` state. Also checked: failure publication retention (`build_loop.rs:583`), the follow-up build landmark (`build_loop.rs:661`), the `capture_served_artifacts` doc and its containment and cycle comments, and the Windows `ERROR_INVALID_FUNCTION` and `symlink_target_containment_unverifiable` docs.
- `state.rs`: `SseClient.sender`, `RuntimeReports`, `RuntimeReportKey`, `OutputCapturePoint` (all three points match their hook sites in `http.rs:79-82`, `110-114` and `sse.rs:106-109`) and the monotonic client ID comment.
- `http.rs`: header, the shared-reader rationale (`44`), the snapshot capture WHAT/WHY (`116-119`), backpressure (`136`), the redirect status doc (`187`), control-character rejection in targets (`212-216`), the header-count convention (`229`), the strict null-code rule (`310`), the `JsonObject` rationale (`326`), report ledger lock holding (`416`), the failed-build HTML policy (`647-648`) and the unrepresentable entry comment (`688-693`).
- `sse.rs`: the header, broadcast coalescing WHAT/WHY, the read-after-registration WHAT/WHY and the keep-alive rationale all match the build-system generation handshake.
- `static_files.rs`: the header URL-boundary statement, `ResolvedRequest` variant docs, `inject_dev_client` placement rationale, `decode_request_path` WHAT/WHY and its per-segment comments, and the step landmarks in resolution.
- `error_page.rs`: the shared styles doc and the compiler-bug page doc.
- `dev_client.rs`: the header, the u64-as-text rationale, the generation handshake comment and the in-script comments (lone surrogates, `!important` isolation, transport-body bound).
- `watch.rs`: the header, the `Drop` panic-reporting rationale and the `fingerprint_from_modified` WHAT/WHY.
- Every production file starts with module documentation.

## Limitations

- Test-file comments were not audited.
- The embedded JavaScript was reviewed for comment accuracy only, not for behaviour.
- No builds or tests were run. All claims come from reading the code.

## Verification

- Date: 2026-12, independent verifier.
- Re-checked: each cited comment and the code it describes in `watch.rs`, `mod.rs`, `state.rs`, `build_loop.rs`, `server.rs`, `http.rs` and `static_files.rs`, against the style guide comment rules and `build-system-design.md` dev publication contract.
- Result: 6 confirmed (F01-F06), 0 corrected, 1 rejected (F07: its fix conflicts with the style guide's comment requirement for invariant-backed `expect`). F01-F06 were open candidates at the end of the original review.
- Static verification only: cited lines were re-read and callers checked by repository-wide `grep` over `src`, `crates`, `xtask` and tests; no builds, tests or lints were run, so reachability and equivalence claims remain unexecuted.

### Remediation verification

Independent review traced the watched path predicate, worker and publication lock boundaries, routing and served generations through their production callers. A second pass confirmed the revised wording distinguishes the initial publication from all later watch-loop publications. A source comparison confirmed the patch changes only comments.

Pinned `cargo fmt --all -- --check`, `git diff --check` and `moth build docs --release` passed. The release build emitted 95 files. No additional runtime tests ran for the comment corrections.
