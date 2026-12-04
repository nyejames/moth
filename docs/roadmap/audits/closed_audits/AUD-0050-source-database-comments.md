# AUD-0050: Source database comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.source_database` - SourceDatabase, source records and registration, IDs, spans and span encoding, line index, frozen identity and snapshot limits under `src/compiler_frontend/source/**`
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Rustdoc was not generated, so claims about rendered documentation follow from attribute placement rather than inspected output.`

## What was inspected

Audited in full (every comment and doc comment in production code under
`src/compiler_frontend/source/`):

- `mod.rs`, `id.rs`, `registration.rs`, `record.rs`, `database.rs` (all 1,812 lines), `span.rs`,
  `span_encoding.rs`, `line_index.rs`, `frozen_identity.rs`, `test_snapshot_limit.rs`.

Context read to verify comment claims, not audited:

- `src/compiler_frontend/source/test_support.rs` (header, context type, resolver helper).
- `src/compiler_frontend/compiler_messages/diagnostics/freeze.rs` (`DomainSource::into_context`,
  `PendingDiagnostics::freeze`) and `src/compiler_frontend/symbols/string_interning.rs`
  (`freeze`, `freeze_flattening`) to establish the production frozen-string owner.
- `src/compiler_frontend/compiler_messages/compiler_errors.rs:215` (`InfrastructureFailure` size
  assertion).
- `src/compiler_frontend/symbols/path_interner/builder.rs` (`try_intern_filesystem_path`).
- `src/compiler_frontend/compiler_messages/render/context.rs` (frozen span resolution).
- Repository-wide searches for `FrozenIdentityHandle` carriers, `for_source(`, `resolver_for(`,
  `from_parts`, `from_shared_strings`, `line_count()`, `utf16_column` and `1C1`.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full, including `Comments as
  reading landmarks`, `No user-input panics` and `Warnings and lints`).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`,
  `docs/roadmap/audit-kinds/comments.md`.
- `docs/compiler-data-layout-design.md`: opening authority text, `Change-control policy`, `Hard
  representation invariants`, `Compilation identity context`, `Source identity and database` (all
  subsections), `Exact compact source spans` (all subsections, including `Span API` and `Line and
  column conversion`), `Frozen render context and cloning policy`, `Deterministic parallel
  construction`, `Validation and anti-drift tests`, `Extension rules`, `Deferred capabilities`,
  `Current implementation map` and `Current architecture summary`.
- `docs/compiler-design-overview.md`: opening authority text and `Architectural invariants`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no prior row for `frontend.source_database`.
- `docs/roadmap/completed_audits_log.md` and `docs/roadmap/audits/closed_audits/`: no Comments
  resolution or report covers `src/compiler_frontend/source/`.
- `docs/bug-reports.md`: no entry for these comments.
- `docs/roadmap/open-audit-findings.md`: only this run and AUD-0049 reference the area. AUD-0049
  (Performance) audits the same files for a different kind and has no overlapping finding.

## Findings

### AUD-0050-F01: Two doc comments are attached to the wrong items

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the late-bound-owner paragraph sits on FrozenSitePathDisplay (frozen_identity.rs:31-44) while FrozenIdentityHandle (46-57) has no type doc, and the compilation-root paragraph opens the SourceDatabaseBuilder doc (database.rs:1028-1030) instead of documenting compilation_root_slot; the tokenizer never names FrozenIdentityHandle.

#### Evidence

- `src/compiler_frontend/source/frozen_identity.rs:31-36` documents a "Late-bound owner for one
  generic body or scope chain's final frozen identity", "created before semantic work can finish"
  and "installed exactly once". That text sits directly above `pub(crate) enum
  FrozenSitePathDisplay` (`:37-44`), a two-variant path-presentation choice. The type it describes,
  `FrozenIdentityHandle` (`:46-57`, with its `OnceLock` and `install` at `:120-139`), has no type
  doc at all.
- `src/compiler_frontend/source/database.rs:1028-1030` begins the `SourceDatabaseBuilder` doc with
  "The reserved compilation-root slot keeps no snapshot and never loads. Its database-backed span
  resolution accepts only the exact empty range `[0, 0)`...". The builder doc proper starts at
  `:1031`. The function the paragraph describes, `compilation_root_slot` (`:1017-1026`), is
  undocumented.

#### Counter-explanation tested

Rustdoc attaches `///` to the next item, so these are not shared module-level notes. Neither
paragraph is accurate for the item it documents: `FrozenSitePathDisplay` owns no identity and is
never installed, and `SourceDatabaseBuilder` does not create or resolve the root slot. The
displaced handle text also overstates its scope. "Retained tokens always carry this handle
alongside their `SourceId`" (`frozen_identity.rs:34-35`) does not match the tokenizer, which never
names `FrozenIdentityHandle`. Carriers are AST scope contexts, generic artefacts, HIR builders and
project diagnostics.

#### Violated contract or cost

Style guide `Comments as reading landmarks`: important structs need intent comments, and comments
must stay aligned with the current design. A reader hovering `FrozenSitePathDisplay` gets the
handle's lifecycle contract. A reader opening `FrozenIdentityHandle`, the late-bound owner that
donor spans depend on, gets nothing about install-once semantics or why a missing identity must
stay observable.

#### Root owner

`src/compiler_frontend/source/frozen_identity.rs` and `src/compiler_frontend/source/database.rs`.

#### Suggested correction

Non-authorising. Move the late-bound-owner paragraph onto `FrozenIdentityHandle`, correct the
token-carrier sentence to name the actual carriers, and give `FrozenSitePathDisplay` a one-line
doc. Move the compilation-root paragraph onto `compilation_root_slot` or delete it as a repeat of
`SourceId::COMPILATION_ROOT` (`id.rs:14-21`).

#### Fix scope and preserved invariants

Comment-only. No code movement.

#### Required validation

`cargo doc` or a rustdoc check for broken intra-doc links. Comment-only changes need no behavioural
gate.

#### Linked findings

None.

### AUD-0050-F02: `SourceId` docs call its slot index a "source-record" index

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - id.rs:1, 8, 33, 43 and 50 call the slot index a source-record index although record.rs:1-5 and database.rs:46-48 separate slots (addressed by SourceId) from the dense loaded-record array.

#### Evidence

`src/compiler_frontend/source/id.rs` describes the identity with pre-split terminology:

- `:1` "Compact identities for retained frontend source records."
- `:8` "Identity of one source record in a frontend source database."
- `:33` `try_from_index`: "Convert a zero-based source-record index into its non-zero identity".
- `:43` `index`: "Return the zero-based source-record index addressed by this identity."
- `:50` `physical_index`: "the reserved compilation-root record".

The current model splits a slot from a record. `SourceSlot` exists for every registered candidate
and is addressed by `SourceId` (`database.rs:46-48`: "Slot order is the identity order `SourceId`
addresses"). `SourceRecord` exists only after a load and sits in a separate dense `loaded` array
addressed by the private `LoadedSourceIndex` (`record.rs:38-56`, `database.rs:726-735`). The
data-layout authority states it directly: "`SourceId` identifies one source slot ... only a
successfully loaded slot has a `SourceRecord` snapshot" (`Source identity and database >
SourceId`).

#### Counter-explanation tested

*"Record" is used loosely for "row".* The source module itself now uses "record" as a precise
type name (`SourceRecord`, `loaded_record`, `source_record`), and `record.rs:1-5` defines the
slot/record distinction. Within the module the loose reading is therefore the wrong one. The
privacy of `LoadedSourceIndex` stops external misuse, but `database.rs` holds `slots` and `loaded`
side by side. Anyone editing it who trusts `SourceId::index()` as "the record index" would index
`loaded` with a slot index. That reads the wrong snapshot whenever an earlier slot failed or is
pending, because the two arrays diverge.

#### Violated contract or cost

Style guide: comments use current type names and stay aligned when behaviour changes. The stale
wording invites the exact slot/record confusion the split exists to prevent.

#### Root owner

`src/compiler_frontend/source/id.rs`.

#### Suggested correction

Non-authorising. Replace "source record" with "source slot" in the module header, type doc and
index-method docs. State once that a loaded record is reached only through its slot's load status,
never through `SourceId::index()`.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read-through against `record.rs` and the data-layout `SourceId` section. No behavioural gate.

#### Linked findings

None.

### AUD-0050-F03: Frozen-identity docs name the test-only `from_parts` as the production root freeze

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - from_parts is cfg(test) (frozen_identity.rs:176-177), yet the module doc (8-18) and from_shared_strings doc (186-190) name it as the creator of the shared allocation; production contexts come only from freeze.rs:56-60 through from_shared_strings and from_frozen_sources.

#### Evidence

- `src/compiler_frontend/source/frozen_identity.rs:8-12` (module doc) says
  "[`FrozenIdentityContext::from_parts`] consumes the merged root [`StringTable`] and a finalized
  [`SourceDatabase`]".
- `:14-18` describes "each additional domain" using `from_shared_strings` "with a clone of the
  root's shared string allocation".
- `:186-190` (`from_shared_strings` doc) says sharing "shares the one merged root string allocation
  created by [`Self::from_parts`]".

`from_parts` is `#[cfg(test)]` (`:176-177`). In production every context, including the first
domain's, is built by `PendingDiagnostics::freeze`
(`compiler_messages/diagnostics/freeze.rs:163-184`). That function wraps the boundary's
`FrozenStringTable` in one `Arc` and calls `from_shared_strings` or `from_frozen_sources` for each
domain through `DomainSource::into_context` (`freeze.rs:50-65`). No root/additional split exists.
The shared allocation comes from the diagnostic freeze, not from `from_parts`.

#### Counter-explanation tested

*The doc describes the conceptual model, and `from_parts` is a convenience over it.* The doc names
a specific constructor as the creator of the allocation that production consumers share and
directs the reader to it. A maintainer tracing where the shared string table originates, or adding
a new domain, would look for a production `from_parts` caller and find none. The conceptual claim,
one frozen string allocation shared by every domain in a freeze, is still true and worth keeping.

#### Violated contract or cost

Style guide: module documentation should explain data flow and must not describe ownership that
lives elsewhere. Comments kind: "Comments use current type, module and stage names. They do not
claim ownership of work performed elsewhere."

#### Root owner

`src/compiler_frontend/source/frozen_identity.rs`.

#### Suggested correction

Non-authorising. Rewrite the module doc and `from_shared_strings` doc to say that the owning
diagnostic freeze creates one shared `FrozenStringTable` and builds every domain's context through
`from_shared_strings` or `from_frozen_sources`. Mark `from_parts` as the test fixture shortcut.

#### Fix scope and preserved invariants

Comment-only. Keep the "no source text or string allocation is copied" claim, which remains true.

#### Required validation

Read-through against `freeze.rs`. No behavioural gate.

#### Linked findings

None.

### AUD-0050-F04: `source/mod.rs` omits two submodules and contradicts `line_index` ownership

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - the mod.rs map omits registration and frozen_identity, and mod.rs:14 denies line/column policy that line_index.rs:10-25 and mod.rs:24 assign to this module.

#### Evidence

- The file map in `src/compiler_frontend/source/mod.rs:22-31` lists `id`, `record`,
  `line_index`, `database`, `span` and `span_encoding`. It omits `registration` (declared at `:39`,
  re-exported as `SourceRegistrationIndex` at `:71`) and `frozen_identity` (declared at `:33`,
  re-exported at `:66-68`). `registration.rs:1-15` explains that `SourceRegistrationIndex` is "the
  single compiler-facing handoff for every source lane" and the meeting point of Stage 0 and
  compiler ordering authority. `frozen_identity.rs` owns `FrozenIdentityContext`, the lookup-only
  identity boundary named by the data-layout authority's `Compilation identity context`. The
  opening paragraphs (`:1-20`) mention neither.
- `mod.rs:14` says "This module does not own tokenizer or line/column policy." `mod.rs:9-10` and
  `:24` say `line_index` "computes" and "owns the borrowed line and column conversions", and
  `line_index.rs:15` says "This module decides how those exact byte ranges become source-facing
  positions". `line_index.rs` defines terminator-offset clamping, EOF resolution and scalar versus
  UTF-16 columns (`:18-25`). That is line/column policy. Only the line-break set is borrowed from the
  tokenizer, as the data-layout authority states under `Line and column conversion`.

#### Counter-explanation tested

*`mod.rs:14` belongs to the span paragraph and means "span resolution does not own line/column
policy".* As written, "This module" in a `mod.rs` header names the source module. `span.rs:13`
already says "This module does not convert bytes to lines or columns" for the span owner, so the
`mod.rs` sentence adds only the false module-wide reading. *The omitted files are discoverable from
the `mod` lines.* The style guide requires `mod.rs` to guide a new reader to "the module's
responsibilities and important files". The two omitted files are the Stage 0 registration handoff
and the frozen render boundary, the two places other subsystems most often enter this module.

#### Violated contract or cost

Style guide `Code style and organisation`: "A reader should understand the module's
responsibilities and important files by opening `mod.rs` first." A reader looking for the
registration handoff or frozen identity owner gets no pointer, and gets a contradictory statement
about where line/column decisions live.

#### Root owner

`src/compiler_frontend/source/mod.rs`.

#### Suggested correction

Non-authorising. Add one map entry each for `registration` and `frozen_identity`. Replace the
`:14` sentence with one that names what the module does not own: the tokenizer's line-break set
and token production.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read-through. No behavioural gate.

#### Linked findings

None.

### AUD-0050-F05: The cold load-failure rationale states a stale payload width

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - record.rs:82 says a read failure is 192 bytes wide, but the stored payload is InfrastructureFailure (database.rs:56), asserted at most 56 bytes at compiler_errors.rs:215.

#### Evidence

`src/compiler_frontend/source/record.rs:80-84` justifies the cold failure array with "a read
failure is rare and 192 bytes wide". The payload stored there is `InfrastructureFailure`
(`database.rs:56`), whose size is asserted at most 56 bytes
(`compiler_messages/compiler_errors.rs:215`). The data-layout authority records the same 56-byte
bound in `Hard representation invariants`.

#### Counter-explanation tested

*192 counts the heap payload behind the failure.* The sentence contrasts the failure's width with
the "dense registration row", which is an inline-size argument. The rationale still holds at
56 bytes, since a `SourceSlot` is already compact and every successful build has no failures. Only
the number is false, and it is the kind of precise-looking figure a reader would trust when
judging a layout change.

#### Violated contract or cost

Comments kind: comments must not make performance or layout claims that the code no longer
supports. A layout reviewer comparing this figure to the asserted bound would suspect a broken
assertion.

#### Root owner

`src/compiler_frontend/source/record.rs`.

#### Suggested correction

Non-authorising. Drop the number ("rare and wider than the dense slot needs") or reference the
asserted bound instead of restating it.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read-through against `compiler_errors.rs:215`.

#### Linked findings

None.

### AUD-0050-F06: Span docs present resolver qualification as the global-span contract, but only test code qualifies resolvers

- State: `closed`
- Kind: `Comments`
- Verification: confirmed with correction - SourceSpan::resolve_with is the only resolver-taking global span operation and is test-only, resolver_for is cfg(test), no production caller of ExtendedSpanResolver::for_source exists and production goes through byte_range; the mod.rs:12-13 citation was removed because LocalSpan::resolve_with is used by production producers, so that sentence is accurate.

#### Evidence

- `src/compiler_frontend/source/span.rs:47-49` (`SourceSpan` doc): "a global span may only resolve
  through a resolver qualified for [`SourceSpan::source`], and every `*_with` operation rejects
  another pairing".
- `span.rs:86-88` (`ExtendedSpanResolver` doc): qualification "through [`Self::for_source`],
  required by every global [`SourceSpan`] operation".
- `span.rs:582-583` (compiler-bug text): "global spans require resolver_for(source)".

The only resolver-taking `SourceSpan` operation is `resolve_with`, which carries
`#[allow(dead_code)]` and a note that it is "Test-only API retained for source/tests/span_tests.rs"
(`span.rs:442-445`). `ExtendedSpanBuilder::resolver_for` is `#[cfg(test)]` (`:610-613`). A
repository search finds no production caller of `ExtendedSpanResolver::for_source`. The search
hits named `for_source` in `hir_expression/templates` belong to an unrelated accumulator type.
Production global resolution goes through `SourceSpan::byte_range` (`:456-463`), which takes a
database, builds its own record resolver internally and never calls `reject_foreign_resolver`. The
data-layout authority's `Span API` confirms "`SourceSpan::resolve_with` is retained for source
tests; production consumers use `byte_range`."

#### Counter-explanation tested

*The comments describe a safety rule that still applies to any future resolver-taking call.* The
rule is sound and `reject_foreign_resolver` enforces it for the one test-only entry point. But the
docs tell a maintainer that production global-span safety comes from qualified resolvers. In fact
it comes from `byte_range` looking the record up by the span's own `SourceId`. The bug message also
names a test-only helper, which a production failure could never have used.

#### Violated contract or cost

Comments kind: comments must not describe a contract the code no longer provides on its main path.
A maintainer adding a production consumer would look for a qualified-resolver API that exists only
under `cfg(test)`, or might promote `resolve_with` out of dead code instead of using `byte_range`.

#### Root owner

`src/compiler_frontend/source/span.rs`. (Verifier note: `mod.rs:12-13` is accurate, because producers do resolve `LocalSpan`s through `LocalSpan::resolve_with` in production, for example `declaration_syntax/declaration_shell.rs:275-276`, so it is not part of this finding.)

#### Suggested correction

Non-authorising. State in the `SourceSpan` and resolver docs that production global resolution
goes through `byte_range` and its owner lookup, and that the qualified-resolver path serves tests.
Reword the compiler-bug text to name `for_source` or the qualification rule rather than the
test-only helper. Whether `resolve_with` should become `#[cfg(test)]` instead of
`#[allow(dead_code)]` is a Style question, recorded as an incidental lead.

#### Fix scope and preserved invariants

Comment-only. Preserve the wrong-source rejection in `reject_foreign_resolver`.

#### Required validation

Read-through against `byte_range` and the data-layout `Span API` section.

#### Linked findings

None.

### AUD-0050-F07: `LineIndex` doc cites an undefined "1C1 table shape"

- State: `closed`
- Kind: `Comments`
- Verification: confirmed with correction - line_index.rs:10 still cites '1C1'; the evidence now notes the one other occurrence in benchmarks/frontend-optimization-results.md, which records 1C1 as a landed slice of a retired plan and so supports the finding.

#### Evidence

`src/compiler_frontend/source/line_index.rs:10`: "The line-start slice inherits the 1C1 table
shape". A repository-wide search of `src/` and `docs/` (`.rs`, `.md`, `.mtf`) finds no other
occurrence of `1C1`. The only other use is historical: `benchmarks/frontend-optimization-results.md:3207,3326-3327` records "1C1 (byte cursor and line index)" as a landed slice of a retired plan, which confirms it is a retired plan-slice label. The rest of the sentence (`:10-13`)
spells out the shape in full.

#### Counter-explanation tested

The label might name a live plan section. No current plan, roadmap entry or authority heading uses
it, and the following clauses already carry the full meaning.

#### Violated contract or cost

Comments kind: no abandoned plans or implementation history Git already records. A reader is sent
looking for a document that does not exist.

#### Root owner

`src/compiler_frontend/source/line_index.rs`.

#### Suggested correction

Non-authorising. Delete "1C1". Optionally point at `line_start_offsets` (`:135-147`), the producer
of the shape.

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

None beyond read-through.

#### Linked findings

None.

### AUD-0050-F08: `logical_path_in_fork` doc opens with an ungrammatical sentence

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - database.rs:440-441 merges two clauses ('while discovery is assembling the closure is complete'), losing the lifetime condition that explains why the path is re-interned by components.

#### Evidence

`src/compiler_frontend/source/database.rs:440-441`: "Source registration owns its own append-only
table while discovery is assembling the closure is complete." Two clauses ("while discovery is
assembling the closure" and "until the closure is complete") have merged. This sentence carries the
reason the method exists: a registration-table `PathId` is foreign to the caller's fork, so it is
re-interned by components.

#### Counter-explanation tested

The following sentences (`:441-443`) partly recover the intent, but the lost clause is the
lifetime condition: when registration's table stops being separate. That is the non-local fact the
doc is there to give.

#### Violated contract or cost

Style guide: comments should be grammatical and readable.

#### Root owner

`src/compiler_frontend/source/database.rs`.

#### Suggested correction

Non-authorising. Restore one clause, for example "owns its own append-only table until discovery
has assembled the complete closure", after confirming which lifetime is meant against
`fork_path_builder` and `adopt_path_builder` (`:408-436`).

#### Fix scope and preserved invariants

Comment-only.

#### Required validation

Read-through.

#### Linked findings

None.

### AUD-0050-F09: Dense-index `expect` calls state their assumption without the bound that proves it

- State: `closed`
- Kind: `Comments`
- Verification: confirmed (2026-12, independent verifier) - record.rs:46-50 and 66-70 expect on u32 conversion with messages that restate the assumption but not the SourceId::try_from_index slot bound (database.rs:867-869) that proves authored input cannot reach them, as style-guide 'No user-input panics' requires.

#### Evidence

`src/compiler_frontend/source/record.rs:46-50` (`LoadedSourceIndex::from_index`) and `:66-70`
(`LoadFailureIndex::from_index`) panic through `expect("source database cannot contain more than
u32::MAX loaded records")` and the load-failure equivalent. The proof is non-local. A record or
failure row is pushed only by a successful `Pending` transition of one slot (`database.rs:551-588`,
`:659-669`), so each array is no longer than the slot table. Slots are bounded by
`SourceId::try_from_index` (`id.rs:37-41`, `database.rs:867-869`), which turns overflow into the
typed `SourceIdentityTableFull` capacity diagnostic. Neither comment nor message names that chain.

#### Counter-explanation tested

*The message is the justification.* It restates the assumption ("cannot contain more than") but
not why authored input cannot violate it. Without the slot bound, a reader checking the
no-user-input-panics rule cannot tell whether an oversized project reaches this panic. It cannot,
because registration rejects it first. That is exactly the locally evident reason the style guide
requires.

#### Violated contract or cost

Style guide `No user-input panics`: "Any invariant-backed `unwrap`, `expect` or unchecked
assumption needs a locally evident reason it cannot fail and a comment as to why."

#### Root owner

`src/compiler_frontend/source/record.rs`.

#### Suggested correction

Non-authorising. Add one line on each constructor: each array grows by at most one row per slot
transition, and slot count is bounded by the `SourceId` domain, whose exhaustion is a typed
capacity diagnostic.

#### Fix scope and preserved invariants

Comment-only. Do not change panic behaviour.

#### Required validation

Read-through.

#### Linked findings

None.

## Checked and clean

- **File headers.** Every production file in the area starts with module documentation stating
  its responsibility. `test_snapshot_limit.rs` explains why the gate is thread-local.
- **`registration.rs`** accurately explains the two ordering authorities, Stage 0 logical identity
  versus compiler canonical logical path, and why producers hand over rows rather than sort keys.
  This matches `from_ordered_registration_index` and the sorted constructor in `database.rs`.
- **`record.rs`** `SourceKind`, `SourceLoadStatus`, `SourceSlot` and `SourceRecord` docs match the
  data-layout `Source records` contract, including "`extended_spans: None` means not yet installed,
  not empty" and the provider-owned slot rationale. `ensure_source_snapshot_fits` correctly
  explains why authored oversize is a capacity error and compiler-produced oversize is
  infrastructure.
- **`database.rs`** `SourceDatabase`, `FrozenSourceDatabase`, `freeze`, the three registration
  constructors, `retain_text`, `install_extended_spans`, `source_record`, `insert`, the
  `SourceDatabaseBuilder` lifecycle methods (`new`, `finish_source`, `assemble_finalized_tables`,
  `discard_pending_span_builders_for_capacity_rejected_sources`, `adopt_pending_span_builders`,
  `finish`), `SourceCapacityError`, `SourceDatabaseError` and `map_path_intern_error` docs match
  current behaviour. The portable-key tie-break comment (`:294-296`) explains a real
  Unix-backslash collision. `physical_source_kind` explains why only tests may derive kind from an
  extension.
- **`span_encoding.rs`** documents the frozen 22/10 split, the niche offset and the compile-time
  assertions, all consistent with `Exact compact source spans > Selected LocalSpan split`.
- **`span.rs`** `LocalSpan`, `SourceSpan` ordering, `ExtendedSpanTable`, `SpanCapacityError`,
  `span_within`, `inline_span_within`, `SpanResolutionSources`, `exact_inline`, `narrow_inline`,
  `resolve_compilation_root_range` and `report_unresolvable_index` comments give non-local reasons
  (donor sidecar spans, formatter narrowing, root `[0, 0)` contract) and match the code, apart from
  F06.
- **`line_index.rs`** terminator, EOF, empty-snapshot, scalar-column and UTF-16 rules match the
  data-layout `Line and column conversion` section exactly. The two-pass rationale in
  `line_start_offsets` is accurate, apart from F07.
- **`frozen_identity.rs`** `FrozenIdentityHandle::get`, `shared_context`,
  `for_collision_domain`, `for_collision_local`, the `domain` field rationale,
  `FrozenIdentityContext` type doc and `try_source_record` are accurate, apart from F01 and F03.
- No `TODO`, `FIXME`, `SAFETY` or "temporary" comments exist in the area. `unsafe` is not used.

## Limitations

- Rustdoc output was not generated. F01 relies on attribute adjacency.
- Test files under `source/tests/` and `test_support.rs` were read only to verify claims about
  test-only APIs. Their own comments were not audited.
- Two lint suppressions sit outside this kind's scope. `LineIndex::line_count` has an unexplained
  `#[allow(dead_code)]` (`line_index.rs:44`) and is used only by tests. `SourceSpan::resolve_with`
  uses `#[allow(dead_code)]` for a test-only API instead of `cfg(test)`. Both are recorded as an
  incidental Style lead, not as findings.
- Comments that describe tokenizer, path-interner or diagnostic-freeze behaviour were checked only
  at the handoff into this module.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited comment and the code it describes in `source/mod.rs`, `id.rs`, `record.rs`, `database.rs`, `span.rs`, `line_index.rs` and `frozen_identity.rs`, plus `compiler_messages/compiler_errors.rs:215` and `compiler_messages/diagnostics/freeze.rs:50-65`. Re-ran whole-repo searches for `from_parts`, `from_shared_strings`, `for_source`, `resolver_for`, `.resolve_with(`, `FrozenIdentityHandle` in the tokenizer and `1C1` (including `benchmarks/` and git history).
- Result: 7 confirmed (F01, F02, F03, F04, F05, F08, F09), 2 confirmed with correction (F06, F07), 0 rejected.
- Limitation: static verification only. No builds or rustdoc generation were run.

## Resolution 2026-12-03

F01–F09 are closed. The seven Rust files now document the reserved compilation
root, slot identity, shared frozen contexts, line and span ownership, the boxed
failure carrier, path-fork exhaustion and the bounds used by dense indexes.
The test-only resolver guidance still describes that helper's required input.
An independent source audit and Rust QA checked the wording. Comparison after
excluding comment lines found identical Rust code, and scoped formatting and
whitespace checks passed.
