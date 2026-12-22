# AUD-0049: Source database performance

- State: `complete`
- Kind: `Performance`
- Area: `frontend.source_database` - SourceDatabase, source records and registration, IDs, spans and span encoding, line index, frozen identity and snapshot limits under `src/compiler_frontend/source/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. No benchmark, profile or data_layout_memory_probe run was possible, so every finding is unmeasured structural cleanup and no speedup or memory saving is claimed.`

## What was inspected

Audited in full (production code under `src/compiler_frontend/source/`):

- `mod.rs`, `id.rs`, `registration.rs`, `record.rs`, `database.rs` (all 1,812 lines), `span.rs`,
  `span_encoding.rs`, `line_index.rs`, `frozen_identity.rs`, `test_snapshot_limit.rs`.

Caller evidence read but not audited:

- `src/compiler_frontend/source/test_support.rs` (header and context type).
- Line-index and span consumers: `src/compiler_frontend/compiler_messages/render/context.rs`
  (`resolve_span_in_frozen`, `frozen_logical_path`), the only production `line_index` consumer.
- Registration lanes: `src/build_system/create_project_modules/compilation.rs` (package
  `from_ordered_registration_index` near line 1546, project `append_ordered_registration_index`
  near line 3064), `src/build_system/create_project_modules/source_preparation.rs` (traversal
  `insert` at lines 62 and 139), `discovery_finalization.rs` (sorted lane, line 415).
- `logical_path_in_fork` callers in `src/compiler_frontend/pipeline.rs` and
  `source_preparation.rs`; `retained_text` and `get_by_canonical_path` caller inventory across
  `src/build_system/create_project_modules/` and `src/compiler_frontend/single_source_compilation/`.
- `src/compiler_frontend/symbols/path_interner/builder.rs` and `fork.rs`
  (`try_intern_filesystem_path`) for the duplicated UTF-8 check.
- `src/compiler_frontend/compiler_messages/diagnostics/freeze.rs` (`DomainSource::into_context`,
  `PendingDiagnostics::freeze`) for frozen-context construction and string sharing.
- `src/compiler_frontend/symbols/string_interning.rs` (`freeze`, `freeze_flattening`).
- `src/compiler_frontend/hir/constraint_facts/analysis.rs` and `hir/hir_builder/metadata.rs`
  call sites of `SpanResolutionSources::span_within`.
- `src/projects/html_project/moth_template/bundle.rs` (test-only module, confirmed `#[cfg(test)]`
  in `src/projects/html_project/mod.rs`).

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`,
  `docs/roadmap/audit-kinds/performance.md`.
- `docs/compiler-data-layout-design.md`: opening authority text, `Change-control policy`, `Design
  goals`, `Non-goals`, `Hard representation invariants`, `Compilation identity context`, `Source
  identity and database` (all subsections), `Exact compact source spans` (all subsections),
  `Frozen render context and cloning policy`, `Tooling host isolation`, `Deterministic parallel
  construction`, `Performance evidence and acceptance`, `Validation and anti-drift tests` (layout
  and span property tests), `Extension rules`, `Deferred capabilities`, `Current implementation
  map` and `Current architecture summary`. Path-interning, token, diagnostic-store and MON
  sections were skimmed only for boundaries with this area.
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for `frontend.source_database`. The `build.stage0`
  Performance row (AUD-0002, stale) covers Stage 0 discovery, not this owner.
- `docs/roadmap/completed_audits_log.md`: AUD-0005-F02 closeout notes positions now come from byte
  spans plus `source::line_index`; no source-database performance resolution exists.
- `docs/roadmap/audits/closed_audits/`: no report covers `src/compiler_frontend/source/`.
- `docs/bug-reports.md`: no entry for the source database, line index, span encoding or
  registration rows. The unrelated Stage 0 reserved-root graph entry was checked and does not
  overlap.
- `docs/roadmap/open-audit-findings.md`: only this run and AUD-0050 reference the area.
- Data-layout `Deferred capabilities`: line-index caches, hot/cold `SourceRecord` split,
  extended-span deduplication and snapshot compression are explicitly deferred and are not
  reported here.

## Findings

### AUD-0049-F01: Logical-row derivation allocates a sort key and fallback root that most registration lanes discard

- State: `closed`
- Kind: `Performance` (structural, unmeasured)
- Verification: confirmed (2026-12, independent verifier) - portable_sort_key (database.rs:1705-1708) is read only by the sorted constructor's sort (293-300), while append_ordered_logical_rows (354-363) and insert (798-807) read only logical.path, the single-file fallback root is rebuilt per row, and try_intern_filesystem_path rejects non-UTF-8 with the same full logical path that map_path_intern_error maps to the same error; recorded correctly as unmeasured structural cleanup.

#### Evidence

`logical_source_path` in `src/compiler_frontend/source/database.rs:1685-1714` builds a
`LogicalSourcePath { path, portable_sort_key }` (struct at `database.rs:1663-1667`) for every
registered row:

- `database.rs:1705-1708` allocates `portable_sort_key` with
  `logical.to_str().ok_or_else(...)?.replace('\\', "/")`, one new `String` per row.
- `database.rs:1697-1700` (single-file mode, no resolver) allocates
  `entry_file_path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))` once
  per row, although the value depends only on `entry_file_path` and
  `logical_path_for_single_file_mode` (`database.rs:1803`) takes only `&Path`.

The only reader of `portable_sort_key` is the sort in
`from_registration_index_sorted_by_logical_path_with_path_builder` (`database.rs:293-300`). The
other two production lanes compute it and drop it unread:

- The ordered Stage 0 lane: `from_ordered_registration_index` / `append_ordered_registration_index`
  (`database.rs:312-346`) pass rows to `append_ordered_logical_rows`, which reads only
  `logical.path` (`database.rs:356-359`). Production callers are package registration in
  `src/build_system/create_project_modules/compilation.rs` (near line 1546) and project
  registration (near line 3064), so every source of every project and package boundary pays one
  discarded `String`.
- The traversal lane: `SourceDatabase::insert` (`database.rs:798-807`) reads only `logical.path`.
  Production callers are `source_preparation.rs:62` and `:139`, once per discovered source.

The `to_str()` check bundled into the sort-key computation is also duplicated on those lanes:
`try_intern_filesystem_path` (`symbols/path_interner/builder.rs:140-145`) rejects the same
non-UTF-8 logical path component by component, and `map_path_intern_error`
(`database.rs:1788-1790`) maps that rejection to the same `non_utf8_logical_path_error` with the
same logical path.

#### Counter-explanation tested

- *The sort key is needed to keep identity order deterministic.* True for the sorted traversal
  lane, which keeps it. The ordered lane preserves Stage 0 order by contract (`database.rs:305-311`)
  and `insert` assigns provisional traversal-local IDs that the discovery barrier re-sorts later,
  so neither consults the key.
- *The early `to_str()` check is load-bearing because it fails before any path is interned.* It
  validates the complete ordered batch before interning mutates either table. A later review found
  that project registration can still finalize and publish the config-seeded database after an
  append error. The eager check therefore protects mutation and failure ordering even when the
  interner would diagnose the same spelling.
- *The cost is negligible.* Probably, for small projects. This finding claims no speedup; it
  records allocations whose values have no reader on two of three lanes, so removing them
  deletes work rather than adding a mechanism.

The allocation finding would be disproved by a production reader of
`LogicalSourcePath::portable_sort_key` outside the sorted constructor. The config-seeded fallback
establishes why the UTF-8 check must stay with derivation.

#### Violated contract or cost

Style guide `Copies and cloning` (avoid allocation that no consumer needs) and the Performance
checklist's "temporary conversion buffers" and repeated per-row computation of row-invariant data.
The current shape also hides that only one lane owns ordering: the shared `LogicalSourcePath`
type makes the sort key look like a property of every registration row.

#### Root owner

`src/compiler_frontend/source/database.rs`: `logical_source_path`, `LogicalSourcePath` and
`logical_rows_for_registration_index`.

#### Suggested correction

Non-authorising. Return only the logical `PathBuf` from `logical_source_path`, and compute the
portable sort key inside the sorted constructor, where its only consumer lives. Derive the
single-file fallback root as a borrowed `&Path` once per call instead of a per-row `PathBuf`. Let
path interning own the non-UTF-8 rejection on the ordered and traversal lanes. The sorted lane
still needs the UTF-8 view to build its key.

#### Fix scope and preserved invariants

Source database registration only. Preserve canonical identity order on all three lanes, the
`portable_sort_key` then componentwise `Path` tie-break (`database.rs:294-299`), the non-UTF-8
infrastructure error text and path, the duplicate-canonical-path and conflicting-logical-path
checks, and the fact that no slot is pushed when any row of an ordered batch fails to intern.

#### Required validation

Targeted source database tests (`source/tests/database_tests.rs`, including the deterministic-order,
backslash tie-break and non-UTF-8 cases), Stage 0 discovery and package registration tests, then
`just validate` at the branch checkpoint. No benchmark is required for an allocation deletion
under the lower acceptance threshold. `just bench-frontend-check` could overturn the
recommendation only if it showed a regression.

#### Linked findings

None.

#### Resolution 2026-12-03

Ordered registration and single-row insertion skip the unused portable sort-key allocation. Sorted registration still compares portable spelling, then native path components. Eager UTF-8 validation remains before interning. The no-resolver fallback is reached by test-only callers and keeps its existing behavior. Independent source review and 29 source database tests plus 28 Stage 0 source-tree tests passed. No timing improvement was measured.

## Checked and clean

- **Line index construction.** `line_start_offsets` (`line_index.rs:147-180`) runs once per
  retained snapshot inside `SourceDatabase::retain_text` (`database.rs:574`), after the size check
  and before the snapshot is boxed. The two-pass count-then-fill shape is deliberate and documented,
  and sizes the boxed table exactly. `LineIndex` is a borrowed `Copy` view (`line_index.rs:26-30`).
  Its constructors (`FrozenSourceDatabase::line_index`, `FrozenIdentityContext::line_index`) do one
  slot lookup and never rebuild line starts. The only production consumer,
  `render/context.rs::resolve_span_in_frozen`, builds one view per span.
- **Span decoding.** Inline resolution is shift-and-mask arithmetic (`span_encoding.rs:249-271`).
  Extended resolution is one bounds-checked slice index (`span.rs:662-664`). `SourceSpan::byte_range`
  does one O(1) slot lookup and never scans source or tokens, matching `Exact compact source spans
  > Logical bit layout`.
- **Snapshot ownership.** `retain_text` moves the caller's `String` into `Box<str>`. Freeze
  (`SourceDatabase::freeze`, `database.rs:196-210`) destructures and moves slots, records and the
  path builder without cloning text, line starts or extended tables. `FrozenIdentityContext`
  shares strings through one `Arc` per freeze batch (`compiler_messages/diagnostics/freeze.rs`), and
  `DomainSource::Shares` reuses an earlier context rather than refreezing it. No `Clone` exists on
  `SourceDatabase`, `FrozenSourceDatabase`, `SourceRecord` or `FrozenIdentityContext`, matching
  `Compilation identity context`.
- **Extended-span builders.** `ExtendedSpanBuilder::freeze` converts `Vec` to boxed slice once.
  `SourceDatabaseBuilder::sync_loaded_records` (`database.rs:1359-1373`) only extends the dense
  state array by newly loaded records, so repeated `split()` calls are amortised O(1).
  `assemble_finalized_tables` and `finish` are single linear passes over slots. The `mem::replace`
  state transitions move builders and tables without copying entries.
- **Lookups.** `SourceDatabase::get`, `loaded_record`, `retained_text`, `source_record` and the
  frozen equivalents are direct dense indexing through `SourceId::index()` and
  `LoadedSourceIndex`, with no hashing. `canonical_to_id` is an `FxHashMap` used only during
  construction and dropped at freeze.
- **Canonical-path storage.** Each registered path is held twice until freeze: as the
  `canonical_to_id` key (`database.rs:870`, `canonical_path.clone()`) and as the slot's
  `canonical_os_path`. Removing the duplicate would need a self-referential or raw hash-table index
  that the repository does not currently depend on. That adds structure for an unmeasured,
  construction-only saving, so it does not meet the higher acceptance threshold and is not filed.
- **`logical_path_in_fork`** (`database.rs:444-478`) allocates one components `Vec` per call. Its
  production callers run once per prepared source or per capacity failure. A reusable scratch
  buffer would widen every caller's signature for a per-source allocation, so it is not filed.
- **Rare paths.** `discard_pending_span_builders_for_capacity_rejected_sources` uses
  `slice::contains` inside `retain` (O(pending x rejected)), but runs only after an authored
  snapshot-size rejection. `ExtendedSpanTable::repeated_rows` is quadratic but compiled only under
  `data_layout_memory_probe`, over tables the corpus census bounds at 18 rows.
- **Instrumentation.** `SourceDatabaseRetentionMetrics` and its collectors are compiled only with
  `data_layout_memory_probe`, and the test snapshot limit only under `cfg(test)`. Neither adds
  work to ordinary builds.

## Limitations

- No measurement of any kind was possible: no build, benchmark, profile or memory probe ran. All
  conclusions are structural.
- `Box<str>` conversion in `retain_text` may reallocate when the reader's `String` has spare
  capacity. Whether Stage 0 readers produce exact-capacity strings is a measurement question
  (`data_layout_memory_probe` reports text length, not reader capacity) and was not traced.
- Consumers were traced only to judge repeated line-index construction, span decoding and snapshot
  cloning. Diagnostic rendering cost beyond `resolve_span_in_frozen` (for example the per-call
  scratch `Vec` in `frozen_logical_path`) belongs to the renderer area and was not audited.
- Path-interner internals (`symbols/path_interner/**`) and tokenizer span production are separate
  owners and were read only at the handoff.
- Test files under `source/tests/` and `test_support.rs` were treated as caller evidence and not
  audited for performance.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened `database.rs` registration code (`logical_source_path`, `LogicalSourcePath`, `logical_rows_for_registration_index`, the sorted and ordered constructors, `append_ordered_logical_rows`, `insert`, `map_path_intern_error`), `symbols/path_interner/builder.rs::try_intern_filesystem_path`, and the production callers in `compilation.rs:1546`, `compilation.rs:3064` and `source_preparation.rs:62,139`.
- Result: 1 confirmed (F01), 0 corrected, 0 rejected.
- Limitation: static verification only. No builds, tests, benchmarks or memory probes were run, so the finding stays unmeasured structural cleanup.
