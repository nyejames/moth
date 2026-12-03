# DRAFT: Integration-case selection and list/run consistency

> **DRAFT — NOT A FORMAL AUDIT REPORT.** No `AUD-####` ID is reserved. Draft-local IDs
> (`DRAFT-F01` …) are placeholders and must be renumbered if the report is promoted. This file
> records no coverage. It is not listed in `open-audit-findings.md` and does not update
> `audit-log.md`. AUD-0027 through AUD-0064 belong to an active remediation branch
> (`fcd972e3b`), so the next free ID must be checked again at promotion time. No command was run.
> All line references are to the working tree of branch `audit/tests-harness-selection-draft`,
> which the manager reports as clean at published main `d6b323082777e73663c8eacd6e03852f97d7e769`.
> This author did not verify that revision independently.

- State: `draft` (read-only discovery; not `in progress` under the audit guide)
- Kind: `Tests`
- Area: `tests.harness` (`partial`): integration-case selection, listing and run-set
  consistency in `src/compiler_tests/integration_test_runner/`, plus the boundary to the
  `moth-cli` tests-command parser in `crates/moth-cli/src/cli.rs`, which the `tests.harness`
  Covers column does not list
- Coverage: `partial` (draft, not recorded)
- Reviewed: `2026-12`
- Baseline: Static reading only. No `cargo`, `moth tests`, `tests --audit` or `tests --list`
  command was run, so no claim depends on execution evidence. The validation state of the
  revision is unknown to this draft. Known pre-existing failures were not checked. The manager
  owns validation and publication.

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
- `crates/moth-cli/src/cli.rs:384-399` (tests-command dispatch), `:635-641`
  (`integration_run_status`), `:760-866` (`parse_tests_command`).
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
- One metadata-only grep of `tests/cases/manifest.toml` for `id`, `contract` or `tags` values
  beginning with `-`. It found none. No fixture `input/`, `expect.toml` or golden content was
  read.

## Authorities read

- `AGENTS.md` (repository rules, testing and audit routes).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audit-kinds/README.md`,
  `docs/roadmap/audit-kinds/tests.md` (in particular §2 line 31 and §3 line 52),
  `docs/roadmap/audits/README.md` (report skeleton).
- `docs/developer-docs/style-guide/testing.mtf` in full. The contracts used here:
  - `:288`: `manifest.toml` is the authoritative case order and every case declares a unique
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
  invocation, code-bearing gate). Used only to name the validation each finding would need.
- `docs/developer-docs/style-guide/style-guide.mtf` (routing requirement).

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md:57`: `tests.harness` has no recorded coverage of any kind.
  `tests.cases` (`:59`) is also empty.
- `docs/roadmap/open-audit-findings.md`: no audit in progress on this tree. Open candidates are
  AUD-0022/0024/0025 (`analysis.numeric_proofs`), which are unrelated.
- Closed reports: AUD-0001 read the runner only as context. AUD-0004-F03 corrected the
  `tests.harness` row path. Neither inspected selection.
- `docs/bug-reports.md`: no entry concerns runner selection, listing or filters.
- `docs/roadmap/plans/built-in-testing-and-test-modules-plan.md:27` separates the future
  user-authored test runner from this `moth tests` harness. There is no overlap.
- `docs/roadmap/evidence/test-footprint-review.md:315` cites `select_cases` as execution
  evidence for a different review, not as audit coverage.
- The active remediation branch `fcd972e3b` (AUD-0027–AUD-0064) was **not inspected**. Its
  findings may overlap this draft. See Limitations.

## Findings

All findings are `candidate` and Tests-kind. Each one describes missing or weak regression
protection for behaviour that is correct today. None claims a current defect. Suggested
corrections do not authorise any change.

### DRAFT-F01: Exact-match selection has no near-miss discriminator for case ID or contract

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
  - `fixture.rs:350-356` sets only `backend_filter`.
  - `cli_tests.rs:288-320` checks parsing only.
  - `tests/runner.rs` never sets a filter.

#### Counter-explanation tested

- *"The implementation is plainly `==`, so the risk is negligible."* That holds today, but the
  Tests evidence bar asks which assertion fails under a realistic wrong implementation. A
  family-selection convenience is a plausible change. Contracts are dotted hierarchies (for
  example `testing.mtf:313`'s `language.bindings.alias_final_use_allows_mutable_rebinding`),
  and the suite already reasons about "contract families" (`testing.mtf:299-301`). A prefix
  match on `--contract` would violate `testing.mtf:327` silently. A substring `--case` would
  silently run extra cases.
- *"The CLI tests protect it."* They do not. `cli_tests.rs:288-320` asserts only that the
  strings reach `TestRunnerOptions`.
- *"Display-name decoy covers exactness."* `selection.rs:46` proves selection reads `case_id`
  rather than `display_name`. It does not distinguish exact from partial matching on
  `case_id`.

What would disprove this: an existing test whose fixture set contains a near-miss ID or
contract (for example `case_a` with `case_a_extra`, or `language.case_a` with
`language.case_a.more`) and asserts its exclusion. None was found in the files searched.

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

`cargo test -p moth --lib integration_test_runner::tests::selection` (targeted).

#### Linked findings

DRAFT-F02 (same fixture set).

### DRAFT-F02: Tag-filter tests pass with tags ignored or composed as OR

- State: `candidate`
- Kind: `Tests`

#### Evidence

- Production uses AND: `runner.rs:273-276`,
  `tag_filters.iter().all(|tag| case.tags.iter().any(..))`.
- `selection.rs:94-108` (`repeated_tags_compose_as_logical_and_with_other_filters`) combines
  tags `["borrows", "diagnostics"]` with `contract = "language.case_c"` and `backend = Html`.
  In the fixture set (`selection.rs:42-73`), contract `language.case_c` alone already narrows
  the result to `case_c [html]`. The assertion (`selection.rs:106-107`, one case, `case_c`)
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
  green run and wastes the narrowing the contract promises.
- *"`fixture.rs` tests cover tags."* `fixture.rs:330-360` filters only by backend, and
  `fixture.rs:362-402` checks that tags survive expansion, not that they select.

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

`cargo test -p moth --lib integration_test_runner::tests::selection`.

#### Linked findings

DRAFT-F01.

### DRAFT-F03: No runner-level test covers the filtered execution set or the empty-selection rejection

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
    `fixture.rs:350` call `select_cases` directly and never go through `run_loaded_suite`.

#### Counter-explanation tested

- *"This is wiring; one shared call makes list and run equal by construction."* True for the
  present structure, and that is why list/run *set* equality is recorded as clean below. The
  finding is narrower. The two runner-owned behaviours that the selection contract depends on
  (the empty-selection rejection and execution consuming the selected set) have no owner. The
  rejection is real logic with its own error kind, and its removal changes the CLI exit status
  from failure to success.
- *"Unit tests of `select_cases` suffice."* They prove the filter function, not that
  `run_loaded_suite` uses its result or rejects an empty one.
- *"The no-match case is deliberate convenience."* `runner.rs:92-96` shows the opposite intent
  for execution. See unverified lead DRAFT-L01 for the contract silence about `--list`.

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
outside this draft.

#### Fix scope and preserved invariants

Test-only. Preserve policy-before-selection ordering (`runner.rs:46,77-81` before `:85`) and the
existing pre-callback rejection tests.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::runner`.

#### Linked findings

DRAFT-L01 (contract question about list behaviour on an empty selection).

### DRAFT-F04: Suite-level case-major order across manifest cases and backends is unprotected, and listing depends on it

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
  print `case_id: a` twice, each block with partial backends. Testing.mtf:330-331 requires the
  listing to report each canonical ID with its selected backend blocks.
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

- *"The loop structure makes case-major order inevitable."* It does today. The regression would
  be a loader or expansion rewrite, for example collecting per backend for a backend filter, or
  a parallel load. No test notices that, although listing correctness and the manifest-order
  contract (`testing.mtf:288,329`) both depend on the invariant.
- *"Listing grouping is the real bug if order changes."* Grouping by consecutive ID is a valid
  design only under the case-major invariant. This finding is about the missing protection of
  that invariant, not the grouping code.
- *"Backend order should follow authored TOML order."* Not established. `testing.mtf:329` says
  "manifest/backend order" without defining whether backend order is canonical or authored.
  This finding asks only for protection of the current canonical order. The definition question
  is DRAFT-L02.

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
backend order until DRAFT-L02 is resolved.

#### Required validation

`cargo test -p moth --lib integration_test_runner::tests::manifest` and
`integration_test_runner::tests::fixture` (and `::reporting` if the listing assertion is
added).

#### Linked findings

DRAFT-L02.

### DRAFT-F05: Duplicate manifest case-ID rejection has no test, and exact `--case` selection depends on it

- State: `candidate`
- Kind: `Tests`

#### Evidence

- `manifest.rs:161-167` rejects a duplicate `id` and is the only uniqueness guard on case IDs.
  `validate_canonical_fixture_root_uniqueness` (`fixture.rs:84+`) keys by fixture root, and
  policy keys by contract and role.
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
  exact in the sense of selecting one canonical case. It is in scope as the precondition of the
  exact-ID contract. Wider manifest validation was not audited.
- *"The canonical manifest has no duplicates."* Possibly, but the current data is not
  regression protection, and this draft did not inspect the full manifest.

What would disprove this: a test, anywhere in the repository, that asserts duplicate-ID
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

DRAFT-F01 (exactness of `--case`).

## Unverified leads and contract questions (not findings)

These lack an established violated contract or execution evidence. Each needs owner input or a
reproduction before it can be filed. They are not Tests findings. Under the audit guide,
out-of-kind items belong in `docs/bug-reports.md`, which this draft may not edit. The manager
should route them.

### DRAFT-L01: `--list` and execution disagree on an empty selection

- Observation: with filters that match nothing, `--list` prints
  "No test cases matched the selection filters." and returns `Ok`
  (`runner.rs:87-90`, `reporting.rs:94-96`). The CLI then exits successfully
  (`cli.rs:386`, `cli.rs:635-641`). Execution with the same filters returns
  `TestRunnerErrorKind::Selection` and exits with failure (`runner.rs:92-96`, `cli.rs:387-397`).
- Contract status: `testing.mtf:316-335` does not specify either outcome. Two readings are
  possible. Listing is informational (an empty list is a valid answer), or list and run should
  agree.
- Not verified: actual CLI exit codes. No command was run.
- Route: a contract question for the `testing.mtf` owner. If the owner requires agreement, it
  becomes a Correctness or Diagnostics item for `docs/bug-reports.md`.
  `tests/reporting.rs:110-115` currently pins the listing text.

### DRAFT-L02: Meaning of "backend order" is undefined

- Observation: `ExpectationToml.backends` is a `BTreeMap` (`expectations.rs:40`), so authored
  TOML order is discarded and backends always appear as `html`, then `html_wasm`. That matches
  `BackendId` declaration order (`types.rs:288-291`) only because the string order coincides.
- Contract status: `testing.mtf:329` says filters "preserve manifest/backend order" without
  saying whether backend order is canonical (`BackendId`) or authored. Manifest order is
  explicitly authored (`:288`).
- Not a defect today: no evidence shows that authored order was intended.
- Route: a documentation or contract clarification for the `testing.mtf` owner. DRAFT-F04
  deliberately protects only the current canonical order.

### DRAFT-L03: CLI value domain is narrower and looser than the manifest's

- Observations:
  - The CLI rejects selection values beginning with `--` (`cli.rs:773,788,803,818`). Manifest
    IDs, tags and contracts are validated only for emptiness and surrounding whitespace
    (`manifest.rs:54-135`). A manifest value beginning with `--` would therefore be loadable
    but not selectable.
  - The CLI accepts whitespace-padded values, checking only `trim().is_empty()`. The manifest
    rejects padded values, so a padded CLI value can never match and falls into the no-match
    path.
- Evidence of impact: none. A metadata-only grep of `tests/cases/manifest.toml` found no `id`,
  `contract` or `tags` value beginning with `-`. Padded CLI input is already reported as a
  no-match by execution, but not by `--list` (DRAFT-L01).
- Status: latent and low. It is recorded only so that a later audit does not rediscover it
  unprompted. No Tests finding.

## Checked and clean

- **Shared policy boundary.** `run_loaded_suite` evaluates policy on the complete suite
  (`runner.rs:46`) and rejects hard findings (`:77-81`) before selection (`:85`), for both list
  and execution. Protected by `tests/runner.rs:96-122`, which uses a callback that panics if
  called. Audit persistence and its option exclusions are protected by
  `tests/runner.rs:52-94,124-205,293-376` and `cli_tests.rs:273-286,340-362,793-800`.
- **List/run selected set.** A single `select_cases` call (`runner.rs:85`) feeds both
  `--list` (`:87-90`) and execution (`:122-132`), so the two cannot select different sets
  under the current structure. The missing runner-level assertion is DRAFT-F03.
- **Metadata rather than display text.** Selection reads `case_id`, `tags`, `contract` and
  `backend_id` (`runner.rs:262-286`), never `display_name`. `selection.rs:46,75-92` proves this
  for case ID with a decoy display name. Metadata survives backend expansion
  (`tests/fixture.rs:362-402`).
- **Backend filter.** It is exact through the `BackendId` enum (`runner.rs:281-283`,
  `types.rs:294-303`). It is protected through loader output by `tests/fixture.rs:330-360` and
  at the CLI by `cli_tests.rs:257-271,384-393`. With only two enum values, there is no partial
  match to discriminate.
- **CLI argument policy** (`testing.mtf:332-333`):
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
- **Selection tests run.** `tests` is `#[cfg(test)]` (`mod.rs:20-21`) and `selection` is
  registered without an extra gate (`tests/mod.rs:15`), so the default `cargo test -p moth`
  lane compiles it. That it actually ran was **not** verified.

## Limitations

- **No execution.** Checklist §3 commands (`tests --audit`, `tests --list --contract <id>`,
  focused `--case`/`--backend` runs) and all Cargo tests were not run. Every "would pass" claim
  above comes from reading the assertions. None was demonstrated by a mutation.
- **Revision not independently verified.** Line numbers come from the working tree as read.
  The commit identity is the manager's statement.
- **Excluded by instruction:**
  - fixture contents (`tests/cases/*/input`, `expect.toml`, goldens)
  - execution internals (`execution.rs`, `assertions/**`, Node harness, the parallel scheduling
    and index re-sort at `runner.rs:110-134`)
  - security reproduction
  - active implementation owners, including the remediation branch `fcd972e3b`
- **Overlap unknown.** Findings AUD-0027–AUD-0064 on `fcd972e3b` were not read and may already
  cover any of DRAFT-F01–F05 or L01–L03. Check before promotion.
- **Not audited:** `policy.rs`; the inventory sections of `reporting.rs` (`:141` onward); terse
  reporting; most of `tests/fixture.rs` and `tests/manifest.rs` beyond the cited ranges;
  `fixture.rs` path containment; `tests/expectations.rs`; and the remaining `tests.harness`
  surfaces (`test_support`, `test_fs`, `test_diagnostics`, `frontend_pipeline_tests.rs`).
- **Search scope.** Absence claims ("no test asserts …") rest on searches of `src/` and
  `crates/` (and `xtask/` for `select_cases`/`run_loaded_suite`). Integration fixtures cannot
  call these Rust functions, so this scope is believed sufficient. It is still a search result,
  not a proof.
- **Coverage is not complete.** This draft records no coverage. A formal run must reserve an
  ID, establish the baseline and re-challenge each candidate on the then-current tree.
