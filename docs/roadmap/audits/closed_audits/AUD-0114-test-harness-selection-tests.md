# AUD-0114: Integration-case selection and list/run consistency tests

- State: `complete`
- Kind: `Tests`
- Area: `tests.harness` - integration-case selection, listing and execution boundaries, including canonical IDs and manifest/backend ordering.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Revision `17eaa6626`. `cargo test -p moth --lib integration_test_runner` returned 356 passed, 0 failed, 0 ignored, 0 measured and 8,444 filtered out. The test binary build reported one macOS linker warning about the `__eh_frame` section exceeding the compact unwind table limit. These are default-feature library test results, not mutation or full-suite evidence. All source citations use this revision.

## Provenance

Drafted against `d6b323082` on `audit/tests-harness-selection-draft` and recorded as AUD-0065 in `892b64eeb`. That ID now belongs to the closed [wiring baseline diagnostics audit](../closed_audits/AUD-0065-wiring-baseline-diagnostics.md). This report renumbers the draft and establishes a new baseline. `origin/audit/tests-harness-selection-draft` is retained at `892b64eeb`.

## What was inspected

Paths below are relative to `src/compiler_tests/integration_test_runner/` unless otherwise noted.

- `runner.rs`, `types.rs` and `errors.rs`: option validation, selection, listing, no-match and execution handoffs.
- `manifest.rs`, `fixture.rs`, `expectations.rs` and `reporting.rs`: canonical identity, suite loading and backend expansion order, listing grouping.
- Selection-relevant assertions in `tests/{selection,runner,manifest,fixture,reporting}.rs` and the registrations in `tests/mod.rs`. Targeted searches checked for other callers and assertions in `src/`, `crates/` and `xtask/`.
- `crates/moth-cli/src/cli.rs` and `crates/moth-cli/src/tests/cli_tests.rs`: parser and exit-status boundary context, not audited coverage.

## Authorities read

- [Audit guide](../../audit-guide.md), [Tests checklist](../../audit-kinds/tests.md) and [report schema](../README.md).
- [Testing standards](../../../developer-docs/style-guide/testing.mtf), especially canonical manifest metadata and focused integration selection, and the documentation checkpoint in [validation](../../../developer-docs/style-guide/validation.mtf).

## Existing findings and active plans checked

The audit log had no previous `tests.harness` coverage. The open-findings index, completed log and bug queue showed no overlapping selection finding or lead. AUD-0004-F03 corrected the ledger's harness path rather than checking selection. The [built-in testing plan](../../plans/built-in-testing-and-test-modules-plan.md) separates its future user-authored `moth test` from this repository's `moth tests` harness.

## Findings

The candidates describe regression gaps, not failures of the current selector. Suggested corrections do not authorise changes.

### AUD-0114-F01: Exact-match tests lack near misses

- State: `closed`
- Kind: `Tests`

#### Evidence

`runner.rs:269-280` compares case ID and contract by equality. `tests/selection.rs:42-73` supplies no other ID or contract containing the selected spelling or differing only in case. Replacing equality with prefix or substring matching leaves the asserted results unchanged for `case_a` and `language.case_c` (`tests/selection.rs:75-108`).

#### Counter-explanation tested

The display-name decoy distinguishes a case ID from display text, not exact from inexact ID matching. The CLI test checks the option payload, not selection (`crates/moth-cli/src/tests/cli_tests.rs:288-319`). A test that excludes a near miss which otherwise passes the active filters would disprove the gap.

#### Violated contract or cost

The exact `--case` and `--contract` matches required by `testing.mtf:329` have no assertion that distinguishes them from partial matches.

#### Root owner

`tests/selection.rs`.

#### Suggested correction

Add near misses to the existing fixture set. Assert that the tests exclude them while retaining the exact matches.

#### Fix scope and preserved invariants

Test only. Keep the display-name decoy and order checks.

#### Required validation

Run `cargo test -p moth --lib integration_test_runner::tests::selection`. The strengthened assertions should distinguish exact matching from prefix and substring matching.

#### Linked findings

AUD-0114-F02 shares the fixture set.

#### Resolution

Accepted as a test-only fix and resolved on `fix/bounded-regressions-dec24` (after `392fc465e`) in `src/compiler_tests/integration_test_runner/tests/selection.rs` without changing selector production policy. Added prefix, substring, case-variant and display-name decoys for `case_id` and prefix, substring, case-variant and `None` decoys for `contract`, while preserving the `"unrelated display name [html]"` decoy and exact order checks. Verified by `CARGO_BUILD_JOBS=1 MOTH_TEST_THREADS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 MATRIX_WORKERS=1 cargo test -p moth --lib integration_test_runner::tests::selection` (`5 passed; 0 failed; 0 ignored; 0 measured; 8991 filtered out`) and an independent read-only QA review confirming mutation resistance against `starts_with`, `contains`, `eq_ignore_ascii_case`, `None` and omitted predicates.

### AUD-0114-F02: Tag tests cannot detect OR or ignored tags

- State: `closed`
- Kind: `Tests`

#### Evidence

`runner.rs:273-276` requires every requested tag. The AND test chooses the only `language.case_c` fixture, whose backend and tags already match (`tests/selection.rs:65-71,94-108`). An OR predicate or no tag predicate would still select it. The order test requests `integration`, which every fixture already carries (`tests/selection.rs:42-73,110-132`).

#### Counter-explanation tested

Metadata expansion checks tag carriage, not filtering (`tests/fixture.rs:362-401`). An excluded case that meets the other filters and has only one of the two requested tags would disprove the gap.

#### Violated contract or cost

The tag conjunction and filter composition required by `testing.mtf:330-331` lack an assertion that detects a dropped or weakened tag predicate.

#### Root owner

`tests/selection.rs`.

#### Suggested correction

Include a case that passes the other selection criteria but has only one of the requested tags. Assert the selected IDs exclude it.

#### Fix scope and preserved invariants

Test only. Keep coverage of tag composition with contract and backend filters.

#### Required validation

Run `cargo test -p moth --lib integration_test_runner::tests::selection`. The strengthened test should distinguish AND from OR and from omitting the tag predicate.

#### Linked findings

AUD-0114-F01 shares the fixture set.

#### Resolution

Accepted as a test-only fix and resolved on `fix/bounded-regressions-dec24` (after `392fc465e`) in `src/compiler_tests/integration_test_runner/tests/selection.rs` without changing selector production policy. Added `case_c` (both tags), `case_c_borrows_only` (first-only), `case_c_diagnostics_only` (second-only) and `case_c_neither_tag` (neither) sharing `contract = Some("language.case_c")` and `BackendId::Html`, plus `case_c [html_wasm]` and `case_d [html]` decoys, and verified both standalone tag conjunction and composed tag/contract/backend filtering. Added a non-`"integration"` entry to the order test so the tag predicate discriminates while preserving manifest-then-backend order. Verified by `CARGO_BUILD_JOBS=1 MOTH_TEST_THREADS=1 RUST_TEST_THREADS=1 RAYON_NUM_THREADS=1 MATRIX_WORKERS=1 cargo test -p moth --lib integration_test_runner::tests::selection` (`5 passed; 0 failed; 0 ignored; 0 measured; 8991 filtered out`) and an independent read-only QA review confirming mutation resistance against `any(...)`, single-tag and omitted predicates.

### AUD-0114-F03: Filtered execution and no-match rejection lack runner coverage

- State: `closed`
- Kind: `Tests`

#### Evidence

`run_loaded_suite` feeds listing and execution from one selection (`runner.rs:85-96,123-132`). An empty filtered run returns `Selection` (`errors.rs:152-157`). The ten runner tests construct single-case suites without selection filters (`tests/runner.rs:17-43` and calls at `60,99,133,175,216,249,298,337,380,408`). The empty-list assertion exercises formatting, not execution (`tests/reporting.rs:109-115`).

#### Counter-explanation tested

Direct `select_cases` tests do not ensure execution consumes its result. Removing the empty-run guard would let a mistyped filter execute nothing, leaving no incorrect results for the CLI to report (`runner.rs:136,241-242,259`, `types.rs:362-364`, `crates/moth-cli/src/cli.rs:636-641`). The CLI status test covers only non-empty summaries (`crates/moth-cli/src/tests/cli_tests.rs:719-737`). A runner test of the selected execution set or one asserting `Selection` would disprove the corresponding gap.

#### Violated contract or cost

`testing.mtf:331` requires filters to compose for execution. The Tests checklist (`tests.md:31`) requires checking that selected cases actually execute. A zero-case success would make a mistyped focused run look green.

#### Root owner

`tests/runner.rs`.

#### Suggested correction

Use the existing execution callback to assert the exact executed case/backend set for a filtered multi-case suite. Assert separately that an unmatched filter returns `Selection` without invoking the callback.

#### Fix scope and preserved invariants

Test only. Keep policy before selection and do not require callback order in parallel execution.

#### Required validation

Run `cargo test -p moth --lib integration_test_runner::tests::runner`.

#### Linked findings

Lead L01 concerns how the CLI documents the current empty-run and empty-list outcomes, not whether they should change.

#### Resolution

Accepted and verified in `ddcc5d5e0`. `tests/runner.rs` runs one selected case with wrong-case and wrong-backend decoys and checks the resulting triage record. The same unmatched filter lists zero results but returns `Selection` on execution. Neither path runs a case or writes triage. Independent review traced both outcomes to CLI exit status; the runner and CLI tests passed on integration.

### AUD-0114-F04: Suite order across cases and backends lacks a combined test

- State: `closed`
- Kind: `Tests`

#### Evidence

`fixture.rs:78-83,378-424` appends each case's backend expansions before moving to the next manifest case. The backend map yields key order (`expectations.rs:40,187-195`), presently HTML then HTML-Wasm. `reporting.rs:100-115` groups adjacent entries by case ID. A backend-major sequence such as `a[html], b[html], a[html_wasm]` would list `a` twice.

#### Counter-explanation tested

The manifest-order test has only HTML fixtures (`tests/manifest.rs:33-43,208-233`). Backend expansion tests cover one case at a time (`tests/fixture.rs:307-327,361-401`). The selection test starts with an already ordered list and the listing test provides one case's two adjacent backends (`tests/selection.rs:110-132`, `tests/reporting.rs:61-107`). An assertion through the actual suite loader with two cases and multiple backends would disprove the gap.

#### Violated contract or cost

The authoritative manifest order and grouping of each ID with its selected backends (`testing.mtf:290-291,331-333`) have no combined assertion.

#### Root owner

`tests/manifest.rs`, where `manifest_order_is_preserved` already exercises the suite loader.

#### Suggested correction

Extend that test with two multi-backend cases and check the full case/backend sequence or grouped listing.

#### Fix scope and preserved invariants

Test only. Preserve authored manifest order, case-local grouping and current backend output. Do not settle authored versus canonical backend order here.

#### Required validation

Run `cargo test -p moth --lib integration_test_runner::tests::manifest` and the fixture and reporting filters if their assertions change.

#### Linked findings

Lead L02 concerns what the standards mean by backend order.

#### Resolution

Accepted and verified in `ddcc5d5e0`. The suite-loader test `manifest_order_is_preserved_with_canonical_backend_order_per_case` passed on integration. Independent review confirmed that its two dual-backend cases and reversed backend tables distinguish manifest case order, canonical `html` then `html_wasm` order within each case, and backend-major grouping.

### AUD-0114-F05: Duplicate manifest IDs lack a rejection test

- State: `closed`
- Kind: `Tests`

#### Evidence

`manifest.rs:161-167` rejects duplicate IDs. Without that guard, two valid entries with distinct roots could share one ID. The exact filter would then select both, and adjacent entries would appear under one listing block (`runner.rs:269-272`, `reporting.rs:100-115`). The duplicate-ID error has no assertion in the searched Rust sources.

#### Counter-explanation tested

`tests/manifest.rs:321-335,400-435` checks duplicate tags and duplicate canonical roots with distinct IDs. The root guard keys on paths, not IDs (`fixture.rs:86-105`). A rejection assertion for distinct paths with the same ID would disprove the gap.

#### Violated contract or cost

The unique canonical ID rule (`testing.mtf:290-291`) is a precondition of unambiguous `--case` selection (`testing.mtf:329`).

#### Root owner

`tests/manifest.rs`.

#### Suggested correction

Use the existing parser helper (`tests/manifest.rs:21-31`) with two valid entries that share an ID but not a path. Assert the manifest error kind and duplicated ID.

#### Fix scope and preserved invariants

Test only. Keep the distinct tag and path checks.

#### Required validation

Run `cargo test -p moth --lib integration_test_runner::tests::manifest`.

#### Linked findings

AUD-0114-F01 concerns the exact match that relies on uniqueness.

#### Resolution

Accepted and verified on `feature/post-structural-hardening` after `fd5b8f488`. The parser test `rejects_duplicate_manifest_ids_with_distinct_paths` requires a manifest error naming the repeated ID even when the paths differ. All 17 manifest and 364 runner tests passed. Selection and path checks are unchanged.

## Checked and clean

- Listing and execution share selection and reject hard policy findings before selecting cases (`runner.rs:42-46,79-96,123-132`, `tests/runner.rs:95-122`).
- Filtering reads typed metadata, not the display name. The backend equality filter has a discriminating HTML/HTML-Wasm fixture (`runner.rs:262-285`, `tests/selection.rs:42-56,75-92`, `tests/fixture.rs:329-359`).
- Backend expansion preserves case ID, tags, contract and role (`fixture.rs:409-423`, `tests/fixture.rs:380-401`).

## Limitations

- Partial coverage. This audit did not inspect policy internals, inventory and terse rendering, path containment, execution internals, assertion engines, shared compiler test support or frontend pipeline tests. CLI parsing was read as boundary context only.
- The library baseline used the default feature set. No mutations, feature matrix, full fixture execution or suite inventory audit ran. The candidate regression scenarios are deductions from the current assertions.
- All three draft leads were verified separately and routed to the [bug queue](../../../bug-reports.md), not indexed as Tests findings. L01 reproduced on the registered suite with an unmatched ID. L02 and L03 reproduced with an isolated manifest and no case compilation. No registered metadata beginning with `--` was found. The lead reproductions establish current behaviour, not the intended policy.
