# AUD-0238: Integration test runner inventory-report projection redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `tests.harness` - inventory-report projection boundary (`reporting.rs` inventory projection, `runner.rs` audit handoff, projected `types.rs` helpers, and `tests/reporting.rs`).
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Revision `b60fdb61bbf715a068f63520030ad4d29504a9bc` (exact tree `d4a91b3292a9e1225a7906a5b1e53b5763fb8138`, clean local `main` with prior serial `validate-full` passing 4552/4552 integration). Static source trace; no production or test files modified. Docs check run on the audit-only tree.

## What was inspected

Paths below are relative to `src/compiler_tests/integration_test_runner/` unless otherwise noted.

Audited in scope:

- `reporting.rs` (lines 1-673: `RepositoryRevision`, `RunIdentity`, `SuiteInventoryReport`, `InventorySummary`, `InventoryCase`, `InventoryBackend`, `build_suite_inventory_report`, `build_inventory_summary`, `build_backend_inventory`, `success_assertion_kinds`, `success_weak_contract_reviews`, `failure_weak_contract_reviews`, `failure_assertion_kinds`, `warning_mode_label`, `warning_codes`, `golden_mode_label`, `discover_repository_revision`, `classify_revision_failure`, `write_suite_inventory_report`, `write_started_suite_inventory_report`, `write_report_atomically`).
- `runner.rs` (lines 32-77: `run_loaded_suite` audit branch and policy/inventory handoff).
- `types.rs` (inventory-projected types and helpers: `TestCaseSpec`, `ExpectedOutcome`, `RenderedOutputExpectation::{is_present, assertion_count}`, `SuccessExpectation`, `SuccessContract`, `FailureExpectation`, `DiagnosticMatchMode`, `WarningExpectation`, `GoldenMode`, `GoldenExpectation`, `BackendId`, `CaseRole`).
- `tests/reporting.rs` (lines 1-825: inventory projection, summary, weak-contract, revision, and run-identity tests).

Read as boundary context only (not audited coverage):

- `mod.rs`, `policy.rs`, `fixture.rs` (lines 1-120, 350-430), `tests/runner.rs` (lines 1-431), `assertions/goldens.rs` (lines 195-225; line 29 via grep), and `xtask/src/honesty_audit.rs` (lines 680-780, 1090-1260).

## Authorities read

- `AGENTS.md`
- [Audit guide](../../audit-guide.md), [Redundancy checklist](../../audit-kinds/redundancy.md), and [report schema](../README.md)
- [Testing standards](../../../developer-docs/style-guide/testing.mtf) (lines 1-450)
- [Validation gates](../../../developer-docs/style-guide/validation.mtf) (lines 1-800)
- [Test footprint review](../../evidence/test-footprint-review.md)

## Existing findings and active plans checked

- [Audit log](../../audit-log.md): the `tests.harness` row had only `Tests 2026-12 AUD-0114 partial`, which explicitly excluded inventory and terse reporting.
- [AUD-0114](./AUD-0114-test-harness-selection-tests.md): at review, `F01`/`F02` were closed and `F03`-`F05` were open selection/order/duplicate-ID test gaps with no overlap with inventory projection.
- [Open audit findings](../../open-audit-findings.md), [bug reports](../../../bug-reports.md), and [roadmap](../../roadmap.md): no overlapping inventory-projection redundancy findings, bugs, or active plans.

## Findings

### AUD-0238-F01: Warning classification is duplicated across success/failure emitters and re-derived by scanning label vectors in `build_inventory_summary`

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `reporting.rs:354-355` and `reporting.rs:391-392` project `warning_mode` via `warning_mode_label` (`reporting.rs:522-528`) and `warning_codes` (`reporting.rs:530-535`).
- `success_assertion_kinds` (`reporting.rs:467-469`) and `failure_assertion_kinds` (`reporting.rs:516-518`) both match `WarningExpectation::Exact(_)` to push `"expected_warning"`.
- `success_weak_contract_reviews` (`reporting.rs:484-486`) and `failure_weak_contract_reviews` (`reporting.rs:498-500`) both match `WarningExpectation::Ignore` to push `"warnings_ignored"`.
- `build_inventory_summary` (`reporting.rs:297-298`) then recovers `expected_warning_backend_blocks` and `warning_ignore_backend_blocks` by scanning `backend.assertion_kinds.contains(&"expected_warning")` and `backend.weak_contract_reviews.contains(&"warnings_ignored")`. Every other summary counter reads a typed or count field on `InventoryBackend` directly (for example, `backend.acceptance_only` at `reporting.rs:300` and `backend.diagnostic_match == Some(DiagnosticMatchMode::Contains)` at `reporting.rs:306`).

#### Counter-explanation tested

All helpers live in `reporting.rs`, and scanning the emitted label vectors keeps summary counters aligned with the serialized labels. This fails because `InventoryBackend` already uses a typed lowercase-serialized enum (`DiagnosticMatchMode` in `types.rs:180-194`) for `diagnostic_match` and reads it directly in `build_inventory_summary`. String-scanning derived label vectors creates untypechecked string coupling (a label rename silently zeroes summary counters) and repeats `WarningExpectation` branching across four helpers. Disproved if `warning_mode` had semantics distinct from `WarningExpectation`, or if `"expected_warning"`/`"warnings_ignored"` could be emitted from non-warning sources (they cannot).

#### Violated contract or cost

Single-owner fact derivation (`AGENTS.md` and `redundancy.md` section 3): coordinated string-literal edits and duplicated warning classification across success and failure branches. No performance speedup is claimed.

#### Root owner

`src/compiler_tests/integration_test_runner/reporting.rs` (with a `WarningMode` enum on `WarningExpectation` in `src/compiler_tests/integration_test_runner/types.rs`).

#### Suggested correction

Consolidate locally and move the mode label to its owner: add a `WarningMode` enum (`Ignore`, `Forbid`, `Exact`) with `#[serde(rename_all = "lowercase")]` derived from `WarningExpectation` in `types.rs`, store `warning_mode: WarningMode` on `InventoryBackend` (deleting `warning_mode_label`), read `backend.warning_mode` directly in `build_inventory_summary`, and emit the warning-driven labels once in `build_backend_inventory` instead of duplicating them in both success and failure helpers.

#### Fix scope and preserved invariants

Harness-internal (`reporting.rs`, `types.rs`). Must preserve exact schema-10 JSON keys, lowercase string values (`"ignore"`, `"forbid"`, `"exact"`), `assertion_kinds` and `weak_contract_reviews` element order, and all `xtask/src/honesty_audit.rs` summary counter names.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::reporting` and `cargo test -p moth --lib integration_test_runner::tests::runner`.

#### Linked findings

None.

#### Resolution

Fixed on branch `fix/aud-0238-harness-inventory-redundancy` (from `0547b49d0475651a2939d3a6981a0bb1d1ad57a8`): added `WarningMode` (`Ignore`, `Forbid`, `Exact`) with lowercase `Serialize` and `WarningExpectation::mode` in `types.rs`; changed `InventoryBackend::warning_mode` to `WarningMode`; deleted `warning_mode_label`; read `backend.warning_mode` directly in `build_inventory_summary`; and emitted `"expected_warning"` and `"warnings_ignored"` once in `build_backend_inventory` after the `Success`/`Failure` match (preserving element order). Extended `tests/reporting.rs` with lowercase `warning_mode` checks and a failure-mode `WarningExpectation::Exact` case. Independently verified (`PASS`) with zero surviving `warning_mode_label` or label-vector scans, `cargo test -p moth --lib integration_test_runner` (362/362 passed), and `cargo clippy -p moth --lib --tests -- -D warnings` (passed).

### AUD-0238-F02: `RenderedOutputExpectation::is_present` and `assertion_count` duplicate the same eight-field assertion list

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `types.rs:112-132` defines `is_present` (`types.rs:112-121`) and `assertion_count` (`types.rs:123-132`) over the identical eight assertion fields (`exact`, `contains`, `not_contains`, `contains_in_order`, `contains_exactly_once`, `runtime_error_contains`, `runtime_trap_contains`, `entry_error_code`), both excluding `math_random_samples`.
- The inventory projection boundary consumes both: `build_backend_inventory` (`reporting.rs:364`) calls `assertion_count()`, `success_assertion_kinds` (`reporting.rs:433`) calls `is_present()`, and `build_inventory_summary` (`reporting.rs:293`) checks `backend.rendered_output_assertion_count > 0`.

#### Counter-explanation tested

`is_present` short-circuits on the first true field while `assertion_count() > 0` sums all eight fields. This fails because all eight terms are O(1) `Option::is_some` or `Vec::len` reads with no allocation or iteration, called once per backend block outside any hot loop. Keeping two independent eight-field lists creates a drift risk whenever a new rendered-output assertion field is added (as happened with `runtime_trap_contains` and `entry_error_code`), which could silently desynchronize `"rendered_output"` in `assertion_kinds` from `rendered_output_assertion_count` and `summary.rendered_output_backend_blocks`. Disproved if `is_present` and `assertion_count` intentionally disagreed on any field (they do not).

#### Violated contract or cost

Duplicated ownership of rendered-output assertion presence (`redundancy.md` section 3). No performance speedup is claimed.

#### Root owner

`src/compiler_tests/integration_test_runner/types.rs`.

#### Suggested correction

Consolidate locally: implement `RenderedOutputExpectation::is_present(&self) -> bool` as `self.assertion_count() > 0`, keeping the existing method signature for all callers (`expectations.rs`, `fixture.rs`, `assertions/mod.rs`, `reporting.rs`).

#### Fix scope and preserved invariants

Single method body in `types.rs`. Preserves `math_random_samples` exclusion, `entry_error_code = Some(0)` counting, and all caller behaviour.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::reporting` and `cargo test -p moth --lib integration_test_runner::tests::expectations`.

#### Linked findings

None.

#### Resolution

Fixed on branch `fix/aud-0238-harness-inventory-redundancy` (from `0547b49d0475651a2939d3a6981a0bb1d1ad57a8`): changed `RenderedOutputExpectation::is_present(&self) -> bool` in `types.rs` to delegate directly to `self.assertion_count() > 0`, keeping `math_random_samples` excluded and `entry_error_code = Some(0)` counted. Independently verified (`PASS`), `cargo test -p moth --lib integration_test_runner` (362/362 passed), and `cargo clippy -p moth --lib --tests -- -D warnings` (passed).

### AUD-0238-F03: `golden_mode_label` is duplicated identically in `reporting.rs` and `assertions/goldens.rs`

- State: `closed`
- Kind: `Redundancy`

#### Evidence

- `reporting.rs:537-542` defines private `fn golden_mode_label(mode: super::GoldenMode) -> &'static str` (`Strict => "strict"`, `Normalized => "normalized"`), called at `reporting.rs:361`.
- `assertions/goldens.rs:209-214` defines an identical private `fn golden_mode_label(mode: GoldenMode) -> &'static str`, called at `assertions/goldens.rs:29`.
- Sibling enums in `types.rs` already own lowercase string conversion: `DiagnosticMatchMode` (`types.rs:180-194`) and `CaseRole` (`types.rs:421-454`) own both `as_str` and lowercase `Serialize`, and `BackendId` (`types.rs:287-322`) owns `as_str` (without `Serialize`).

#### Counter-explanation tested

A six-line match over a two-variant enum is small, and `assertions/goldens.rs` is a sibling consumer. This fails because both modules serialize or display the exact same canonical lowercase names of `GoldenMode`, and `types.rs` already owns `GoldenMode` (`types.rs:216-221`) along with every sibling enum's string mapping (and lowercase `Serialize` on `DiagnosticMatchMode` and `CaseRole`). Moving `as_str` (and `#[derive(Serialize)] #[serde(rename_all = "lowercase")]`) to `GoldenMode` deletes both private copies without adding any new abstraction. Disproved if inventory JSON and golden failure diagnostics intentionally used different labels for `GoldenMode` (they do not).

#### Violated contract or cost

Duplicated enum-label ownership across two modules (`redundancy.md` section 3). Low impact.

#### Root owner

`src/compiler_tests/integration_test_runner/types.rs` (with call-site cleanup in `reporting.rs` and `assertions/goldens.rs`).

#### Suggested correction

Move to owner: add `#[derive(Serialize)] #[serde(rename_all = "lowercase")]` and `pub(crate) fn as_str(self) -> &'static str` to `GoldenMode` in `types.rs`, store `Option<GoldenMode>` (or call `GoldenMode::as_str`) in `reporting.rs`, call `mode.as_str()` in `assertions/goldens.rs`, and delete both private `golden_mode_label` helpers.

#### Fix scope and preserved invariants

`types.rs`, `reporting.rs`, `assertions/goldens.rs`. Preserves exact `"strict"` / `"normalized"` JSON and diagnostic strings.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::reporting`, `cargo test -p moth --lib integration_test_runner::tests::fixture`, and `cargo test -p moth --lib integration_test_runner::tests::expectations` (or `integration_test_runner`).

#### Linked findings

None.

#### Resolution

Fixed on branch `fix/aud-0238-harness-inventory-redundancy` (from `0547b49d0475651a2939d3a6981a0bb1d1ad57a8`): derived lowercase `Serialize` and added `GoldenMode::as_str` in `types.rs`; changed `InventoryBackend::golden_mode` to `Option<GoldenMode>` in `reporting.rs`; replaced the `assertions/goldens.rs` call site with `mode.as_str()`; and deleted both private `golden_mode_label` helpers. Extended `tests/reporting.rs` to assert `"strict"` and `"normalized"` serialization and `golden_backend_blocks`. Independently verified (`PASS`) with zero surviving `golden_mode_label` definitions, `cargo test -p moth --lib integration_test_runner` (362/362 passed), and `cargo clippy -p moth --lib --tests -- -D warnings` (passed).

## Checked and clean

- **Intentional started/completed lifecycle** (`reporting.rs:599-673`, `RunIdentity::{started, completed}`, `write_started_suite_inventory_report` delegating to `write_suite_inventory_report` and `write_report_atomically`): required by `validation.mtf` so an interrupted audit leaves `completed: false` rather than a stale passing report; no duplicated serialization or atomic-write logic.
- **Inventory vs execution evidence separation** (`runner.rs:46-77`, `docs/roadmap/evidence/test-footprint-review.md`): `tests --audit` evaluates `policy::evaluate_suite` once, writes the inventory before returning hard policy errors, invokes zero execution callbacks, and returns `SummaryCounts::default()`.
- **`InventorySummary::baseline_only_backend_blocks`** (`reporting.rs:164`): intentionally retained zero invariant required by `testing.mtf:359` and pinned by `tests/reporting.rs:254, 520`, without reimplementing completeness classification.
- **Adjacent-case grouping in `build_suite_inventory_report`** (`reporting.rs:238-254`): direct single-pass projection without intermediate `CaseGroup` allocations; distinct from `policy::group_cases`, which needs `FindingSortKey` indices across all cases.
- **`RepositoryRevision` and `classify_revision_failure`** (`reporting.rs:40-47, 548-597`): cleanly separates `Commit`, `NotARepository`, and `Unknown { reason }` without duplicating discovery logic.
- **`tests/reporting.rs`**: compact local helpers (`case`, `report_for_cases`) and distinct contract tests, including single-code contract vs repeated-code multiplicity preservation in `inventory_counts_authored_expected_warning_as_a_contract` (`tests/reporting.rs:486`) vs `inventory_serializes_exact_warning_codes_without_a_transitional_count` (`tests/reporting.rs:528`).

## Limitations

- Partial coverage of `tests.harness`: covers only the inventory-report projection boundary (`reporting.rs` inventory types/projection/writing, `runner.rs` audit branch, projected `types.rs` helpers, and `tests/reporting.rs`).
- Explicitly excluded: selection logic, CLI parsing/policy, backend ordering, fixture expansion, backend execution, failure triage/terse/terminal reporters, `policy.rs` internals, shared compiler test support, frontend pipeline tests, and `xtask/src/honesty_audit.rs` (read as boundary context only).
- Static source inspection only; no production or test files were modified. Full compiler validation (`just validate-full`) was not rerun for this docs-only audit run on an already validated tree.
