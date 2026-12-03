# AUD-0065: Integration-case selection and list/run consistency tests

- State: `complete`
- Kind: `Tests`
- Area: `tests.harness` - integration-case selection, listing and run-set consistency in
  `src/compiler_tests/integration_test_runner/`: exact case-ID and contract filters, tag and
  backend filters, manifest and backend ordering, and the list/run boundary. The `moth-cli`
  tests-command parser (`crates/moth-cli/src/cli.rs`) is read as the producer-side boundary. It
  is not part of the `tests.harness` Covers column and receives no coverage from this run.
- Coverage: `partial`
- Reviewed: `2026-12`
- Baseline: Revision `d6b323082777e73663c8eacd6e03852f97d7e769` (published main). The audit
  manager verified the baseline independently. On 2026-12-03 the manager ran
  `cargo test -p moth --lib integration_test_runner::tests::selection`: 3 passed, 0 failed,
  7844 filtered out. That run shows the current selection tests pass at the baseline. It is
  **not** mutation evidence and **not** general validation. The documentation checkpoint gate
  `cargo run --quiet -p moth-cli --bin moth -- build docs --release` passed (95 output files).
  The checklist commands (`moth tests --audit`, `--list --contract`, focused `--case`/`--backend`
  runs), other Cargo tests and `just validate` were not run. Known pre-existing failures were not checked.
  All line references are to the baseline revision.

## Reservation and run history

The guide requires reserving the ID before inspection (`audit-guide.md:60`,
`audits/README.md:15`). This run did not do that. The order was:

1. Read-only discovery and a static draft report were produced first, without an ID. At the
   time, AUD-0027 through AUD-0064 were held by an active remediation branch.
2. The remediation owner then confirmed AUD-0065 for this case-selection audit. The audit
   manager moved the draft to this path.
3. This report formalises that draft. It is the same audit, not a new run. The evidence,
   findings and limits are unchanged except for renumbering, the baseline facts above, the
   overlap check below and the corresponding clean and limitation notes.

No concurrent run on this area was visible during discovery: the branch index had no audit in
progress, and the integrated audit head had no `tests.harness` coverage or findings. The late
reservation still means a concurrent run could not have seen this one before formalisation.

## What was inspected

Audited (read in full for the selection concern):

- `src/compiler_tests/integration_test_runner/runner.rs:17-286`: `run_all_test_cases`,
  `run_loaded_suite` (policy, audit, list, no-match and execution entry) and `select_cases`.
- `src/compiler_tests/integration_test_runner/types.rs:12-62` (`TestRunnerOptions`, `validate`,
  `has_selection_filters`), `:288-321` (`BackendId`), `:332-392` (`SummaryCounts`,
  `IntegrationRunSummary`).
- `src/compiler_tests/integration_test_runner/reporting.rs:93-139` (`format_case_listing`).
- `src/compiler_tests/integration_test_runner/manifest.rs:15-186` (manifest metadata
  validation and ordering).
- `src/compiler_tests/integration_test_runner/fixture.rs:25-82` (suite loading in manifest
  order) and `:330-424` (per-case backend expansion).
- `src/compiler_tests/integration_test_runner/expectations.rs:25-41,149-200` (backend table
  type and iteration).
- `src/compiler_tests/integration_test_runner/errors.rs:106-174` (error kinds and
  constructors).
- Boundary context in `crates/moth-cli/src/cli.rs`: `:384-399` (tests-command dispatch),
  `:635-641` (`integration_run_status`), `:760-866` (`parse_tests_command`).
- Tests:
  - `src/compiler_tests/integration_test_runner/tests/selection.rs` (whole file)
  - `tests/runner.rs` (whole file)
  - `tests/reporting.rs:1-115`
  - `tests/manifest.rs:12-45,205-233` plus a test-name inventory of the file
  - `tests/fixture.rs:300-405`
  - `tests/mod.rs`
  - `crates/moth-cli/src/tests/cli_tests.rs:242-413,719-800`

Context read, not audited:

- `src/compiler_tests/integration_test_runner/mod.rs` (module wiring: `tests` is
  `#[cfg(test)]` and `selection` is registered at `tests/mod.rs:15` without a further gate).
- `src/projects/integration_tests.rs` (re-export used by the CLI).
- `justfile:182,187,202` (`tests --audit` and `tests --terse` invocations).
- `Cargo.toml:17` (`default-members = ["crates/moth-cli"]`).

Targeted searches, not full reads:

- Uses of `select_cases`, `run_loaded_suite`, `tag_filters`, `TestRunnerErrorKind::Selection`
  and the duplicate-case-ID message across `src/`, `crates/` and `xtask/`.
- Test sources that author `html_wasm` before `html`.
- One metadata-only search of `tests/cases/manifest.toml` for `id`, `contract` or `tags`
  values beginning with `-`. It found none. No fixture `input/`, `expect.toml` or golden content
  was read.

## Authorities read

- `AGENTS.md` (repository rules, testing and audit routes).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audit-kinds/README.md`,
  `docs/roadmap/audit-kinds/tests.md` (in particular §2 line 31 and §3 line 52),
  `docs/roadmap/audits/README.md` (report skeleton).
- `docs/developer-docs/style-guide/testing.mtf` in full. The contracts used here:
  - `:288`: `manifest.toml` is the authoritative case order, and every case declares a unique
    canonical `id`.
  - `:302-303`: IDs, tags, contracts and roles are typed runner metadata and must not be
    reconstructed from display text or paths.
  - `:327`: `--case` and `--contract` are exact matches.
  - `:328`: repeatable `--tag` filters compose as logical AND.
  - `:329`: case, tag, contract and backend filters compose and preserve manifest/backend
    order.
  - `:330-331`: `--list` reports canonical ID, selected backend blocks, tags, contract and
    role without compiling.
  - `:332-333`: duplicate singletons, duplicate tags, missing values, unknown flags and
    positional arguments are errors.
  - `:341-344`: list and execution share the policy evaluator and reject hard findings before
    compiling.
  - `:346`: audit cannot be combined with filters or `--list`.
- `docs/developer-docs/style-guide/validation.mtf:1-300` (gate selection, compiler
  invocation, code-bearing gate). Used to name the validation each finding would need and the
  documentation gate this report has not yet passed.
- `docs/developer-docs/style-guide/style-guide.mtf` (routing requirement).

## Existing findings and active plans checked

- Branch `docs/roadmap/audit-log.md:57`: before this run, `tests.harness` had no recorded
  coverage of any kind. `tests.cases` (`:59`) is also empty.
- Branch `docs/roadmap/open-audit-findings.md`: no audit in progress. The open candidates are
  AUD-0022/0024/0025 (`analysis.numeric_proofs`), which are unrelated.
- Integrated audit head `d606641c0` (snapshots of its open-findings index and audit log,
  supplied by the audit manager):
  - It contains AUD-0027 through AUD-0064 and no AUD-0065.
  - Its `tests.harness` row is still unrecorded, and `tests.cases` is empty.
  - No candidate finding in its index names `tests.harness`, `integration_test_runner`, case
    selection, listing or manifest ordering.
  - Its areas cover backends, projects, build, frontend, `crates.moth_host`, `crates.moth_mon`
    and `crates.lappet`, none of which owns these files.
  - Only the index and log were read, not the AUD-0027–AUD-0064 reports themselves.
- Closed reports: AUD-0001 read the runner only as context. AUD-0004-F03 corrected the
  `tests.harness` row path. Neither inspected selection.
- `docs/bug-reports.md`: no entry concerns runner selection, listing or filters.
- `docs/roadmap/plans/built-in-testing-and-test-modules-plan.md:27` separates the future
  user-authored test runner from this `moth tests` harness. There is no overlap.
- `docs/roadmap/evidence/test-footprint-review.md:315` cites `select_cases` as execution
  evidence for a different review, not as audit coverage.

## Findings

All findings are `candidate` and Tests-kind. Each one describes missing or weak regression
protection for behaviour that is correct at the baseline. None claims a current defect.
Suggested corrections seed later triage and do not authorise implementation. The manager's
baseline run of the three `selection` tests (all passing) is consistent with F01 and F02. Those
findings concern what the passing assertions fail to detect, which only a mutation or review of
the assertions can show, and no mutation was run.

### AUD-0065-F01: Exact-match selection has no near-miss discriminator for case ID or contract

- State: `candidate`
- Kind: `Tests`

#### Evidence

- Production compares exactly:
  - `runner.rs:270-272`: `case.case_id == case_id`
  - `runner.rs:278-280`: `case.contract.as_deref() == Some(contract)`
- The only owner is `tests/selection.rs`. Its fixture set (`selection.rs:42-73`) uses IDs
  `case_a`, `case_b`, `case_c` and contracts `language.case_a`, `language.case_b`,
  `language.case_c`. No ID or contract is a prefix, suffix, substring or case variant of
  another.
- `selection.rs:75-92` selects `case_id = "case_a"`. The `contains`, `starts_with`,
  `ends_with` and case-insensitive predicates all select the same two entries the test expects.
- `selection.rs:94-108` selects `contract = "language.case_c"`. A prefix or substring predicate
  still yields only `case_c`, because no other contract contains `language.case_c`.
- No other test sets `case_id` or `contract` on `TestRunnerOptions`:
  - `tests/fixture.rs:350-356` sets only `backend_filter`.
  - `cli_tests.rs:288-320` checks parsing only.
  - `tests/runner.rs` never sets a filter.

#### Counter-explanation tested

- *"The implementation is plainly `==`, so the risk is negligible."* That holds at the
  baseline, but the Tests evidence bar asks which assertion fails under a realistic wrong
  implementation. A family-selection convenience is a plausible change. Contracts are dotted
  hierarchies (for example `testing.mtf:313`'s
  `language.bindings.alias_final_use_allows_mutable_rebinding`), and the suite already reasons
  about "contract families" (`testing.mtf:299-301`). A prefix match on `--contract` would
  violate `testing.mtf:327` silently. A substring `--case` would silently run extra cases.
- *"The CLI tests protect it."* They do not. `cli_tests.rs:288-320` asserts only that the
  strings reach `TestRunnerOptions`.
- *"Display-name decoy covers exactness."* `selection.rs:46` proves selection reads `case_id`
  rather than `display_name`. It does not distinguish exact from partial matching on
  `case_id`.

What would disprove this: an existing test whose fixture set contains a near-miss ID or
contract (for example `case_a` with `case_a_extra`, or `language.case_a` with
`language.case_a.more`) and asserts its exclusion. None was found in the searched scope.

#### Violated contract or cost

`testing.mtf:327` ("`--case` and `--contract` are exact matches") has no assertion that
detects a non-exact implementation.

#### Root owner

`src/compiler_tests/integration_test_runner/tests/selection.rs` (unit owner of
`select_cases`).

#### Suggested correction

Non-authorising. Extend the existing `cases()` fixture with one prefix/superstring near-miss
for both case ID and contract, and assert that the near-miss is excluded in the existing exact
case and contract tests. Do not add a new file or a matrix of spellings.

#### Fix scope and preserved invariants

Test-only, in `tests/selection.rs`. Preserve the display-name decoy and the existing order
assertions.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::selection`, plus a temporary
mutation (prefix or substring matching in `select_cases`) to show that the strengthened
assertion fails, removed before commit.

#### Linked findings

AUD-0065-F02 (same fixture set).

### AUD-0065-F02: Tag-filter tests pass with tags ignored or composed as OR

- State: `candidate`
- Kind: `Tests`

#### Evidence

- Production uses AND: `runner.rs:273-276`,
  `tag_filters.iter().all(|tag| case.tags.iter().any(..))`.
- `selection.rs:94-108` (`repeated_tags_compose_as_logical_and_with_other_filters`) combines
  tags `["borrows", "diagnostics"]` with `contract = "language.case_c"` and `backend = Html`.
  In the fixture set (`selection.rs:42-73`), contract `language.case_c` alone already narrows
  the result to `case_c [html]`. The assertion (`selection.rs:106-107`: one case, `case_c`)
  holds when the tag predicate is:
  - correct (AND)
  - OR (`any`)
  - removed entirely
- `selection.rs:110-130` filters on `"integration"`, which every fixture case carries
  (`selection.rs:46-71`). Removing the tag predicate still yields the expected four entries.
- `tag_filters` is set in tests only at `selection.rs:99,115` and parsed at
  `cli_tests.rs:291-311`. No runner-level or fixture-level test sets it.

#### Counter-explanation tested

- *"The test name says AND, so the intent is covered."* The name is not an assertion. No
  fixture case has one requested tag but not the other while also passing the other filters.
- *"OR would be an obvious bug."* `any` versus `all` is a one-token change. A tag filter that
  is silently ignored would make `--tag x` run the whole suite. That failure is invisible in a
  green run and loses the narrowing the contract promises.
- *"`fixture.rs` tests cover tags."* `tests/fixture.rs:330-360` filters only by backend, and
  `tests/fixture.rs:362-402` checks that tags survive expansion, not that they select.

What would disprove this: any assertion that runs `select_cases` with tags only, where at least
one case carries a strict subset of the requested tags and is excluded.

#### Violated contract or cost

`testing.mtf:328` (repeatable `--tag` composes as logical AND) and the tag clause of `:329`
have no assertion that fails under OR or under a dropped tag predicate.

#### Root owner

`tests/selection.rs`.

#### Suggested correction

Non-authorising. In the existing AND test, either drop the contract and backend filters, or add
a case in `cases()` that matches every other filter and carries only one of the two requested
tags. Assert that it is excluded. Separately assert that a tag no case carries selects nothing.

#### Fix scope and preserved invariants

Test-only, in `tests/selection.rs`. Keep the composition-with-other-filters assertion. It
protects a distinct property: filters compose.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::selection`, plus temporary `any`
and no-tag-predicate mutations to show the strengthened assertion fails, removed before commit.

#### Linked findings

AUD-0065-F01.

### AUD-0065-F03: No runner-level test covers the filtered execution set or the empty-selection rejection

- State: `candidate`
- Kind: `Tests`

#### Evidence

- `runner.rs:85` is the only selection point. `runner.rs:87-90` lists `cases`.
  `runner.rs:92-96` returns `TestRunnerError::selection` when the selection is empty and a
  filter is present. `runner.rs:122-132` executes the same `cases`.
- Every `run_loaded_suite` test (`tests/runner.rs:60,99,133,175,216,249,298,337,380` and the
  terse/audit test that follows) builds its suite through `suite_with_case`
  (`tests/runner.rs:17-43`). That helper makes a **single** case and sets **no** selection
  option.
- `TestRunnerErrorKind::Selection` is constructed only at `errors.rs:152-157` and is never
  asserted. The no-match message at `runner.rs:94` occurs nowhere in tests. (The listing
  message at `reporting.rs:95` is asserted by `tests/reporting.rs:110-115`, but that is the
  `--list` path.)
- Consequences that would go undetected:
  - **Guard deleted.** If `runner.rs:92-96` were removed, an unmatched filter (for example a
    mistyped `--case`) would execute zero cases. `SummaryCounts::default()` has
    `incorrect_results() == 0` (`types.rs:362-364`). Non-terse output prints "All tests behaved
    as expected." (`runner.rs:241-242`), and `integration_run_status` returns `Success`
    (`cli.rs:635-641`). `cli_tests.rs:719-737` checks only non-empty summaries.
  - **Filter not applied to execution.** If execution consumed `suite.cases` instead of the
    selected `cases`, every selection test would still pass. `selection.rs` and
    `tests/fixture.rs:350` call `select_cases` directly and never go through
    `run_loaded_suite`.

#### Counter-explanation tested

- *"This is wiring; one shared call makes list and run equal by construction."* True for the
  present structure, which is why list/run *set* equality is recorded as clean below. The
  finding is narrower. Two runner-owned behaviours that the selection contract depends on have
  no owner: the empty-selection rejection and execution consuming the selected set. The
  rejection is real logic with its own error kind, and removing it would change the CLI exit
  status from failure to success.
- *"Unit tests of `select_cases` suffice."* They prove the filter function, not that
  `run_loaded_suite` uses its result or rejects an empty one.
- *"The no-match case is deliberate convenience."* `runner.rs:92-96` shows the opposite intent
  for execution. Unverified lead L01 records that the contract is silent about `--list`.

What would disprove this: a `run_loaded_suite` test with a multi-case suite and a filter that
asserts which cases the execution callback received, or one that asserts
`TestRunnerErrorKind::Selection` for an unmatched filter. None was found among the
`run_loaded_suite` call sites listed above.

#### Violated contract or cost

`testing.mtf:329` (filters compose for execution as well as listing) and `tests.md:31`
("verify that each supposed owner is actually selected and executed … check filters and exact
case or contract IDs") lack a runner-boundary assertion. Losing the selection guard would turn
a mistyped focused run into a silent pass.

#### Root owner

`src/compiler_tests/integration_test_runner/tests/runner.rs` (owner of `run_loaded_suite`
boundary tests).

#### Suggested correction

Non-authorising. Reuse the existing callback seam (`run_loaded_suite`'s `execute_case`
parameter and the `AtomicBool`/panic callbacks already in `tests/runner.rs`):

1. Assert that an unmatched filter returns `TestRunnerErrorKind::Selection` before the
   callback runs.
2. Assert that a filtered multi-case run invokes the callback for exactly the selected
   `case_id`/backend pairs.

Assert the set of executed cases, not execution order. Execution ordering internals are
outside this audit.

#### Fix scope and preserved invariants

Test-only. Preserve policy-before-selection ordering (`runner.rs:46,77-81` before `:85`) and the
existing pre-callback rejection tests.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::runner`.

#### Linked findings

Unverified lead L01 (contract question about list behaviour on an empty selection).

### AUD-0065-F04: Suite-level case-major order across manifest cases and backends is unprotected, and listing depends on it

- State: `candidate`
- Kind: `Tests`

#### Evidence

- How production produces the order:
  - `fixture.rs:78-81` loads manifest cases in order and appends each case's backend
    expansions (`fixture.rs:379-424`). The result is case-major: `a[html], a[html_wasm],
    b[html], …`.
  - Backend order within a case comes from `expectations.rs:40`
    (`BTreeMap<String, BackendExpectationToml>`) iterated at `expectations.rs:188`. That is
    lexicographic key order (`"html" < "html_wasm"`), which currently matches `BackendId`
    declaration order (`types.rs:288-291`).
- `format_case_listing` (`reporting.rs:100-115`) groups **consecutive** entries with equal
  `case_id`. If the list were backend-major (`a[html], b[html], a[html_wasm]`), `--list` would
  print `case_id: a` twice, each block with only some of its backends. `testing.mtf:330-331`
  requires the listing to report each canonical ID with its selected backend blocks.
- Existing assertions only cover the order in isolated pieces:
  - `tests/manifest.rs:209-233` checks manifest order with HTML-only fixtures (written by
    `write_success_fixture`, `tests/manifest.rs:33-43`). A backend-major loader would pass.
  - `tests/fixture.rs:308-328` and `:362-402` check backend expansion for a **single** case.
  - `tests/selection.rs:110-130` feeds a hand-built list already in case-major order and only
    proves that the filter keeps input order.
  - `tests/reporting.rs:61-108` feeds two consecutive entries of one case.
- No test source authors `[backends.html_wasm]` before `[backends.html]`. A search of `src/`
  for that pattern found none.

#### Counter-explanation tested

- *"The loop structure makes case-major order inevitable."* It does at the baseline. The
  regression would be a loader or expansion rewrite, for example collecting per backend for a
  backend filter, or a parallel load. No test would notice, although listing correctness and
  the manifest-order contract (`testing.mtf:288,329`) both depend on the invariant.
- *"Listing grouping is the real bug if order changes."* Grouping by consecutive ID is a valid
  design only under the case-major invariant. This finding is about the missing protection of
  that invariant, not the grouping code.
- *"Backend order should follow authored TOML order."* Not established. `testing.mtf:329` says
  "manifest/backend order" without defining whether backend order is canonical or authored.
  This finding asks only for protection of the current canonical order. The definition question
  is unverified lead L02.

What would disprove this: a suite-level test that loads at least two manifest cases with two
backends each and asserts the full interleaved order, or a listing test over such a suite.
None was found.

#### Violated contract or cost

`testing.mtf:288` (manifest order is authoritative), `:329` (preserve manifest/backend order)
and `:330-331` (listing reports each canonical ID with its selected backends) have no
combined-order assertion.

#### Root owner

`tests/fixture.rs` or `tests/manifest.rs` (suite-load ordering). The listing consequence is in
`tests/reporting.rs`.

#### Suggested correction

Non-authorising. Extend the existing `manifest_order_is_preserved` test, or the
`manifest_metadata_survives_backend_expansion` setup, so that two or more manifest cases each
declare both backends, with at least one expectation authoring `html_wasm` first. Assert the
full `display_name` sequence. Optionally pass the loaded suite through `format_case_listing`
and assert one block per ID. Do not change production ordering.

#### Fix scope and preserved invariants

Test-only. Preserve the manifest-order and per-case expansion tests. Do not define authored
backend order until lead L02 is resolved.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::manifest` and
`integration_test_runner::tests::fixture` (and `::reporting` if the listing assertion is
added).

#### Linked findings

Unverified lead L02.

### AUD-0065-F05: Duplicate manifest case-ID rejection has no test, although exact case selection depends on it

- State: `candidate`
- Kind: `Tests`

#### Evidence

- `manifest.rs:161-167` rejects a duplicate `id` and is the only uniqueness guard on case IDs.
  `validate_canonical_fixture_root_uniqueness` (`fixture.rs:84` onward) keys by fixture root,
  and policy keys by contract and role.
- A search of `src/` and `crates/` finds the "duplicate case id" message only in production
  (`manifest.rs:163`). `tests/manifest.rs` has tests for duplicate tags (`:322-336`) and
  duplicate canonical roots (`:401-435`), but none for duplicate IDs.
- If this guard were removed, two manifest entries with distinct paths and the same `id` would
  load. `--case <id>` (`runner.rs:270-272`) would then select both fixtures. When adjacent,
  `format_case_listing` (`reporting.rs:106`) would merge them into one `case_id` block. That
  contradicts `testing.mtf:288` ("unique canonical `id`") and makes `--case` select more than
  one canonical case.

#### Counter-explanation tested

- *"Duplicate paths are tested, which is similar."* The literal duplicate-path guard
  (`manifest.rs:168-174`) is also untested directly, but it has a second, tested defence:
  canonical-root uniqueness (`tests/manifest.rs:401-435`). Duplicate IDs have no second
  defence.
- *"This belongs to manifest validation, not selection."* The guard is what makes `--case`
  select exactly one canonical case. It is in scope as the precondition of the exact-ID
  contract. Wider manifest validation was not audited.
- *"The canonical manifest has no duplicates."* Possibly, but current data is not regression
  protection, and this audit did not inspect the full manifest.

What would disprove this: a test anywhere in the repository that asserts duplicate-ID
rejection. Only `src/` and `crates/` were searched.

#### Violated contract or cost

`testing.mtf:288` (unique canonical `id`) and, by dependence, `:327` (exact `--case`) have no
regression owner for the uniqueness rule.

#### Root owner

`src/compiler_tests/integration_test_runner/tests/manifest.rs`.

#### Suggested correction

Non-authorising. Add one rejection assertion alongside `rejects_duplicate_manifest_tags`, using
`parse_manifest_source` (`tests/manifest.rs:21-31`) with two entries that share an `id` and
have distinct paths. Assert the manifest error kind (`assert_manifest_kind`,
`tests/manifest.rs:12-19`) and that the message names the ID.

#### Fix scope and preserved invariants

Test-only. Preserve the existing manifest error kind and message shape.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::manifest`.

#### Linked findings

AUD-0065-F01 (exactness of `--case`).

## Unverified leads and contract questions (not findings)

These are not Tests findings and are not listed in the open-findings index. Each lacks an
established violated contract or execution evidence and needs owner input or a reproduction
before anyone files it. The audit guide routes out-of-kind discoveries to `docs/bug-reports.md`.
This formalisation was limited to the report, the open-findings index and the audit log, so
the leads are **not yet routed**. The audit manager or the `testing.mtf` owner should route
them.

### L01: `--list` and execution disagree on an empty selection

- Observation: with filters that match nothing, `--list` prints
  "No test cases matched the selection filters." and returns `Ok`
  (`runner.rs:87-90`, `reporting.rs:94-96`). The CLI then exits successfully
  (`cli.rs:386`, `cli.rs:635-641`). Execution with the same filters returns
  `TestRunnerErrorKind::Selection` and exits with failure (`runner.rs:92-96`, `cli.rs:387-397`).
- Contract status: `testing.mtf:316-335` does not specify either outcome. Two readings are
  possible: listing is informational (an empty list is a valid answer), or list and run should
  agree.
- Not verified: the actual CLI exit codes. No command was run for this lead.
- Route: a contract question for the `testing.mtf` owner. If the owner requires agreement, it
  becomes a bug-queue item. `tests/reporting.rs:110-115` currently pins the listing text.

### L02: Meaning of "backend order" is undefined

- Observation: `ExpectationToml.backends` is a `BTreeMap` (`expectations.rs:40`), so authored
  TOML order is discarded and backends always appear as `html`, then `html_wasm`. That matches
  `BackendId` declaration order (`types.rs:288-291`) only because the string order coincides.
- Contract status: `testing.mtf:329` says filters "preserve manifest/backend order" without
  saying whether backend order is canonical (`BackendId`) or authored. Manifest order is
  explicitly authored (`:288`).
- Not a defect at the baseline: no evidence shows that authored order was intended.
- Route: a documentation or contract clarification for the `testing.mtf` owner. AUD-0065-F04
  deliberately protects only the current canonical order.

### L03: CLI value domain is narrower and looser than the manifest's

- Observations:
  - The CLI rejects selection values beginning with `--` (`cli.rs:773,788,803,818`). Manifest
    IDs, tags and contracts are validated only for emptiness and surrounding whitespace
    (`manifest.rs:54-135`). A manifest value beginning with `--` would therefore be loadable
    but not selectable.
  - The CLI accepts whitespace-padded values, checking only `trim().is_empty()`. The manifest
    rejects padded values, so a padded CLI value can never match and falls into the no-match
    path.
- Evidence of impact: none. A metadata-only search of `tests/cases/manifest.toml` found no
  `id`, `contract` or `tags` value beginning with `-`. Execution already reports padded CLI
  input as a no-match, but `--list` does not (L01).
- Status: latent and low. Recorded only so a later audit does not rediscover it unprompted.

## Checked and clean

- **Shared policy boundary.** `run_loaded_suite` evaluates policy on the complete suite
  (`runner.rs:46`) and rejects hard findings (`:77-81`) before selection (`:85`), for both list
  and execution. Protected by `tests/runner.rs:96-122`, which uses a callback that panics if
  called. Audit persistence and its option exclusions are protected by
  `tests/runner.rs:52-94,124-205,293-376` and `cli_tests.rs:273-286,340-362,793-800`.
- **List/run selected set.** A single `select_cases` call (`runner.rs:85`) feeds both
  `--list` (`:87-90`) and execution (`:122-132`), so the two cannot select different sets
  under the current structure. The missing runner-level assertion is AUD-0065-F03.
- **Metadata rather than display text.** Selection reads `case_id`, `tags`, `contract` and
  `backend_id` (`runner.rs:262-286`), never `display_name`. `selection.rs:46,75-92` proves this
  for case ID with a decoy display name. Metadata survives backend expansion
  (`tests/fixture.rs:362-402`).
- **Backend filter.** It is exact through the `BackendId` enum (`runner.rs:281-283`,
  `types.rs:294-303`). It is protected through loader output by `tests/fixture.rs:330-360` and
  at the CLI by `cli_tests.rs:257-271,384-393`. With only two enum values, there is no partial
  match to discriminate.
- **CLI argument policy** (`testing.mtf:332-333`), read as boundary context:
  - Duplicate singletons: `cli_tests.rs:322-338`.
  - Duplicate tags: `:365-372`.
  - Missing values for all four selection options: `:375-381`.
  - Unknown backend and positional arguments: `:384-393`.
  - Unknown flags: `:408-413`.
  - Composable parsing: `:288-320`.
  - Terse combinations: `:740-800`.
  - Production: `cli.rs:767-864`, followed by `options.validate()`.
- **Option validation.** `TestRunnerOptions::validate` (`types.rs:25-55`) is called both by
  the CLI and again at `runner.rs:20,42`, so library callers cannot bypass the audit, list and
  terse exclusions.
- **Manifest metadata policy relevant to matching.** Empty, whitespace-padded and duplicate
  tags are rejected (`manifest.rs:85-117`, tested at `tests/manifest.rs:46-66,288-336`), so
  tag matching operates on normalised values. Empty or padded contracts are rejected
  (`manifest.rs:119-135`, tested at `tests/manifest.rs:125-144,288-320`).
- **Selection tests are selected and execute.** `tests` is `#[cfg(test)]` (`mod.rs:20-21`)
  and `selection` is registered without an extra gate (`tests/mod.rs:15`). The manager's
  baseline run of `integration_test_runner::tests::selection` executed and passed all three
  tests. Whether the other cited test modules pass at the baseline was not checked.

## Limitations

- **Partial coverage.** Only the selection, listing and list/run subset of `tests.harness` was
  audited. Not audited:
  - `policy.rs`, the inventory sections of `reporting.rs` (`:141` onward) and terse reporting
  - most of `tests/fixture.rs` and `tests/manifest.rs` beyond the cited ranges, and
    `tests/expectations.rs`
  - `fixture.rs` path containment
  - `src/compiler_tests/{test_support,test_fs,test_diagnostics}.rs` and
    `src/compiler_frontend/tests/frontend_pipeline_tests.rs`
- **Excluded by instruction:**
  - fixture contents (`tests/cases/*/input`, `expect.toml`, goldens)
  - execution internals (`execution.rs`, `assertions/**`, the Node harness, and the parallel
    scheduling and index re-sort at `runner.rs:110-134`)
  - security reproduction
  - active implementation owners
- **Execution evidence is minimal.** Only the manager's targeted `selection` run exists (3
  passed). The checklist §3 commands and focused integration runs were not executed. Every
  "would still pass" claim comes from reading the assertions. None was demonstrated by
  mutation.
- **Validation scope.** The documentation release-build gate passed; neither `just validate`
  nor `just validate-full` ran.
- **Late reservation.** Discovery and drafting preceded the AUD-0065 reservation (see
  Reservation and run history).
- **Overlap check is index-level.** The integrated head `d606641c0` was checked through its
  open-findings index and audit log only. The AUD-0027–AUD-0064 reports were not read.
- **Search scope.** Absence claims ("no test asserts …") rest on searches of `src/` and
  `crates/` (and `xtask/` for `select_cases` and `run_loaded_suite`). Integration fixtures
  cannot call these Rust functions, so this scope is believed sufficient. It is still a search
  result, not a proof.
- **Leads not routed.** L01–L03 are not recorded in `docs/bug-reports.md` (see Unverified
  leads).
