# AUD-0047: Diagnostic rendering redundancy

- State: `complete`
- Kind: `Redundancy`
- Area: `frontend.compiler_messages.render` - diagnostic rendering in `src/compiler_frontend/compiler_messages/render/**`: render context, record seam, family prose, terminal, terse, dev-server and infrastructure views
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Caller and reachability claims rest on repository-wide text search (src, crates, xtask), not on compiler output. Per-message wording for syntax shapes the syntax migration will change was excluded by assignment.`

## What was inspected

Production files read in full:

- `render/mod.rs` (1-1390), `render/payload.rs` (1-1185), `render/context.rs` (1-718), `render/subject.rs`, `render/suggestions.rs`, `render/paths.rs`, `render/terminal.rs`, `render/terse.rs`, `render/dev_server.rs`, `render/infrastructure.rs`, `render/constraints.rs`, `render/borrow.rs`, `render/templates.rs` (1-688), `render/calls.rs` (1-970), `render/declarations.rs` (1-848), `render/control_flow.rs` (1-534), `render/import_config.rs` (1-1210).
- `render/syntax.rs`: lines 1-330 in full; lines 330-1048 read as code with string-literal prose lines filtered out (control flow, helpers, renderers, `compiler_bug!` arms and fact handling all read). Message wording there is excluded by assignment.

Context read but not audited (caller and ownership evidence):

- `compiler_messages/display_messages.rs` (1-80), `compiler_messages/diagnostics/reasons.rs` (1690-1871, `InvalidFallibleHandlingReason::message`), `diagnostics/families/choices_control_flow.rs` (440-550, `unit_reason`), `diagnostics/report.rs` (`iter`, `iter_severity`), `diagnostic_types/type_display_snapshot.rs` (40-70, 306-336), `source/frozen_identity.rs` (215-240), `ast/templates/styles/escape_html.rs` (1-60), `projects/dev_server/error_page.rs` (170-195), `style_directives/registry.rs` (40-70), producers of `direct_special_file_import` (`paths/dependency_resolution.rs`, `paths/path_resolution.rs`, `headers/binding_environment/diagnostics.rs`, `build_system/create_project_modules/module_namespace/mod.rs`, `build_system/create_project_modules/discovery_traversal.rs`), `compiler_messages/tests/display_messages_tests.rs` (40-75).
- `render/tests/**` and other test files only through search hits as caller evidence.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/redundancy.md`.
- `docs/compiler-data-layout-design.md`: opening authority text, `Hard representation invariants`, `Design goals` item 6, `Compact diagnostic architecture > Drafts, compaction and frozen report views`, `Single diagnostic schema authority`, `Diagnostic type-display snapshots`, `Frozen render context and cloning policy`, `Failure architecture > Current diagnostic and failure transport` (including `Current failure presentation`), `Current implementation map` (render listing).
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Diagnostics and deterministic identity`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. `docs/roadmap/completed_audits_log.md` and `closed_audits/`: no earlier render audit.
- `docs/bug-reports.md`: no render-machinery entry. "Borrow diagnostic names an internal HIR temporary" is a producer issue, not a render redundancy.
- `AUD-0045` (core redundancy) excludes `render/**`, `reasons.rs` and families. `AUD-0045-F05` (`StoredPlace` mirrors `DiagnosticPlace`) already covers the place conversion read in `render/borrow.rs:61-213`; it is linked, not duplicated.
- `AUD-0039-F03` (dev error pages keep a private copy of the frontend HTML escaper) records the `projects/dev_server` copy and names `render/dev_server.rs:260-273` as out of its area. F04 below owns the render copy.
- Syntax migration plan (`moth-new-syntax`): findings below avoid syntax-shape wording. F05 cites template-structure and loop-header arms only for their unreachable structure; their wording is out of scope.

## Findings

### AUD-0047-F01: Fallible-handling prose has two owners, and seven arms of the second are unreachable

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - unit_reason returns None for exactly the seven data-bearing codes (choices_control_flow.rs:543-549), render/control_flow.rs:182 is the only caller of InvalidFallibleHandlingReason::message, and its seven arms at reasons.rs:1720-1816 carry different, unreachable prose.

#### Evidence

- `render/control_flow.rs:110-185` `invalid_fallible_handling_message` writes the prose for the seven data-bearing codes (`EntryHasIncompatibleError`, `FunctionHasMultipleSuccessReturns`, `IncompatibleCatchErrorTypes`, `CustomErrorMixedWithImplicitFailure` and the three `UnhandledBuiltinFailureIn*` codes). Every other code falls through to `reason.unit_reason().expect(..).message()` at `179-183`.
- `diagnostics/families/choices_control_flow.rs:475-550` `unit_reason` returns `None` for exactly those seven codes (`543-549`), so they never reach `message()`.
- `diagnostics/reasons.rs:1717-1871` `InvalidFallibleHandlingReason::message` still carries arms for all seven: `1720`, `1724`, `1728`, `1734`, `1738`, `1804`, `1816`. Their text differs from the reachable render text. Compare `reasons.rs:1734-1736` with `render/control_flow.rs:161-164`, or `reasons.rs:1720-1722` with `control_flow.rs:137-139`.
- Repository search finds one production caller of `InvalidFallibleHandlingReason::message`: `render/control_flow.rs:182`.

#### Counter-explanation tested

The reason enum might need a message for a caller other than the renderer, such as a test, the terse view or tooling. Search finds no other caller in `src`, `crates` or `xtask`. The seven arms might only exist because the match must be exhaustive, but the text in them is full user prose, not a `compiler_bug!` marker. A maintainer editing either copy has no signal the other copy is dead.

#### Violated contract or cost

`render/mod.rs:3-5` says render is "the only normal place" facts become prose. Data-layout `Design goals` item 6 keeps rendering separate from semantic production, and `AGENTS.md` asks for one owner per rule. Here one diagnostic family's wording is split between `render/` and `diagnostics/reasons.rs`, with a stale second wording for seven reasons. Changing a message means searching two modules and guessing which copy is live.

#### Root owner

`render/control_flow.rs` as prose owner. The stray prose lives in `diagnostics/reasons.rs`, which is outside the core audit's area (`AUD-0045` excludes it).

#### Suggested correction

Non-authorising. Move the unit-code prose into `render/control_flow.rs` as one match over `InvalidFallibleHandlingCode`, which the view already carries. Delete `InvalidFallibleHandlingReason::message` and its seven unreachable arms. If the unit match makes `unit_reason` unused, delete it too.

#### Fix scope and preserved invariants

`render/control_flow.rs`, `diagnostics/reasons.rs` and possibly `families/choices_control_flow.rs`. Rendered text for every reachable code must stay byte-identical. Codes and stable keys stay unchanged.

#### Required validation

Targeted `cargo test` filters for fallible-handling render and integration cases under `tests/cases/` that assert these messages. Run `cargo clippy` to confirm nothing else reads the deleted method.

#### Linked findings

None.

### AUD-0047-F02: Terminal and dev-server views each implement the same label line, source frame and severity presentation

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - the label-line logic (including the identical comment) and severity labels, glyphs and order are duplicated as claimed; the source-frame bullet now states that the geometry primitives are already shared in render/context.rs and only the per-view composition repeats, and the dev-server frame range starts at line 36.

#### Evidence

- Related-label line layout. `render/terminal.rs:157-201` `format_label_messages_from_subject` and `render/dev_server.rs:218-253` both:
  - compute `primary_display_path` from a second `primary_position` resolution
  - destructure `ResolvedDiagnosticLabel`
  - emit `info: - {message}` for a spanless label
  - drop the path when it equals the primary path or is empty
  - omit the ` - ` separator for an empty message
  - `continue` on any other shape

  The only difference is HTML escaping. Both even carry the same comment ("A location-only label carries an empty message...", `terminal.rs:186-187`, `dev_server.rs:240-241`).
- Source-frame geometry. `terminal.rs:108-130` `terminal_source_frame` and `dev_server.rs:36-88` `render_source_frame` both compose the same frame from shared `render/context.rs` primitives (`display_gutter_width`, `primary_caret_padding`, `primary_underline_length`, `expand_tabs_for_display` are already single-owner). The repeated part is the composition, each view computing:
  - the display line label
  - `display_gutter_width`
  - label padding
  - a caret-row indent of `gutter_width + 3` cells (terminal spaces, or HTML `empty_line_label` plus `" | "`)
  - `primary_caret_padding` and `primary_underline_length`
  - `"^"` repetition
  - tab expansion
  - an empty-source-line early exit
- Severity presentation. `terminal.rs:261-275` (`severity_display_name`, `severity_visual`) and `dev_server.rs:24-34` (`severity_display`) hold the same labels and glyphs. The dev-server copy writes them as Unicode escapes.
- Severity order. `[Error, Warning, Note]` followed by `iter_severity` is restated at `terse.rs:36-49`, `dev_server.rs:115-130` and `display_messages.rs:33-43`. Each pass re-filters the whole report set (`report.rs:409-415`).
- `subject.rs:1-6` says the seam exists so the views "share one reading of each record". `context.rs:30-42` already defines a renderer-independent label fact (`ResolvedDiagnosticLabel`). Layout is the step that is not shared.
- `terminal.rs:211-237` `format_terminal_locations_for_test` is a third, test-only copy of the primary-location formatting at `terminal.rs:42-69`.

#### Counter-explanation tested

Terminal and HTML output legitimately differ in markup, colour and escaping. That covers the final string assembly, not the decisions:

- which path to show
- when to omit the separator
- caret geometry
- severity labels
- severity order

Those decisions are identical today, and the data-layout `Current failure presentation` table expects views to differ only in format. A shared layout record would not force shared markup.

#### Violated contract or cost

`payload.rs:3-5` and `subject.rs:3-6` state that the views should differ only in output format. Any change to label suppression, caret width or severity order needs coordinated edits in two or three files, and the test-only copy can drift from the view it claims to test. Primary-position resolution (line-index lookups) runs at least twice per diagnostic per view. No speedup is claimed.

#### Root owner

`render/context.rs` / `render/subject.rs` (renderer-independent facts). The views are consumers.

#### Suggested correction

Non-authorising. Resolve the primary position once in `DiagnosticSubject`. Expose renderer-independent layout records next to `ResolvedDiagnosticLabel`: a label line (location text or none, message, separator rule), a source-frame layout (gutter, label, padded line, caret offset, caret length) and severity label, glyph and display order. Terminal and dev-server then apply colour or escaping only. Replace `format_terminal_locations_for_test` with the shared record.

#### Fix scope and preserved invariants

`render/context.rs`, `subject.rs`, `terminal.rs`, `dev_server.rs`, `terse.rs` and `compiler_messages/display_messages.rs`. Preserve byte-identical terminal, terse and HTML output, HTML escaping of every error-derived string, and severity ordering.

#### Required validation

Render tests in `render/tests/` (source snapshot, family render and paths), dev-server error-page tests and integration diagnostic assertions.

#### Linked findings

AUD-0047-F03 (coordinate conversion is part of the same duplicated layout).

### AUD-0047-F03: One-based coordinate conversion is repeated at six sites through two identical helpers

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed with correction - the two identical i32 helpers and the u32-to-i32 narrowing hold, but there are six call sites (eleven helper calls), not seven; title and cost text corrected.

#### Evidence

- `render/mod.rs:1384-1390` defines `display_line_number` and `display_column_number` with identical bodies (`raw.saturating_add(1).max(1)` on `i32`).
- Every caller first narrows a `u32` `LinePosition` field with `i32::try_from(..).unwrap_or(i32::MAX)`:
  - `context.rs:260-265`
  - `terminal.rs:48-51`
  - `terminal.rs:114`
  - `terminal.rs:226-228`
  - `terse.rs:112-114`
  - `dev_server.rs:48-50`
- There are no other callers in `src`, `crates` or `xtask`.

#### Counter-explanation tested

The `i32` signature might serve a caller with negative raw values. Every caller passes a `u32` position, so the negative branch (`.max(1)`) and the narrowing are never exercised. The two names might document line and column separately, but the shared position type can name them just as well.

#### Violated contract or cost

The one-based display rule for a `DiagnosticPrimaryPosition` lives in six call sites (eleven helper calls) instead of on the position. A change such as saturating policy, column base or UTF-16 columns for tooling must be repeated at every site. It also carries a lossy `u32`→`i32` narrowing nobody needs.

#### Root owner

`render/context.rs` (`DiagnosticPrimaryPosition`).

#### Suggested correction

Non-authorising. Give `DiagnosticPrimaryPosition` `display_line()` and `display_column()` returning `u32` (saturating `+1`). Delete both `mod.rs` helpers and the per-site narrowing. `ResolvedDiagnosticLabel` can store the same `u32` values.

#### Fix scope and preserved invariants

`render/mod.rs`, `context.rs`, `terminal.rs`, `terse.rs` and `dev_server.rs`. Rendered coordinates stay identical for every representable position.

#### Required validation

Source snapshot and terse render tests.

#### Linked findings

AUD-0047-F02.

#### Resolution 2026-12-03

Diagnostic positions own the shared one-based conversion. The current i32 display cap holds for all u32 values and is pinned by the new coordinate test. All 99 compiler diagnostic renderer tests passed.

### AUD-0047-F04: The dev-server diagnostic renderer keeps a private copy of the frontend HTML escaper

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - render/dev_server.rs:260-273 escapes the same five characters to the same entities as push_escaped_html_text and is called 14 times in the file; AUD-0039-F03 (verified) owns the projects copy.

#### Evidence

- `render/dev_server.rs:260-273` `escape_html` replaces `& < > " '` with `&amp; &lt; &gt; &quot; &#39;`, scalar by scalar. It is called 14 times in the same file.
- `ast/templates/styles/escape_html.rs:33-52` `push_escaped_html_text` (`pub(crate)`, same crate and same `compiler_frontend` tree) performs the same five replacements with the same entities. Its header (`escape_html.rs:3-13`) says it is "the single allocation-free writer for the five HTML-sensitive bytes" so consumers do not duplicate "the same five-byte escape loop".
- `AUD-0039-F03` records a third identical copy at `projects/dev_server/error_page.rs:178-191`.

#### Counter-explanation tested

Diagnostic HTML might need a different escape set from template output, for example for attribute values. Both functions escape the same five characters to the same entities, and the render copy is also used for the `href` attribute (`dev_server.rs:62`), which the shared writer's set covers. A dependency from `compiler_messages/render` on `ast/templates/styles` might look like a layering problem. Both are frontend-internal and the writer has no template-specific inputs. If the location is the objection, the fix is to move the writer to a neutral frontend owner, not to keep a copy.

#### Violated contract or cost

`AGENTS.md`: "Share only identical behaviour with a clear owner. Reuse existing utilities." This is security-relevant escaping, and a fix to the escape set in one copy would not reach the others. The render copy also allocates per call where the shared writer appends.

#### Root owner

`ast/templates/styles/escape_html.rs` (declared owner).

#### Suggested correction

Non-authorising. Delete `render/dev_server.rs` `escape_html` and write through `push_escaped_html_text`. Fix this together with `AUD-0039-F03` so one owner remains. If cross-module placement is a concern, relocate the shared writer once and update all three callers.

#### Fix scope and preserved invariants

`render/dev_server.rs` (and the AUD-0039-F03 site). Escaped output must stay byte-identical, and every error-derived string must still be escaped.

#### Required validation

Dev-server HTML render tests and `src/projects/dev_server/tests/error_page_tests.rs`.

#### Linked findings

AUD-0039-F03.

#### Resolution 2026-12-03

The dev diagnostic renderer uses the same five-character HTML writer as the page renderer across all 14 existing text and attribute contexts. Independent review confirmed unchanged entities and markup. The diagnostic renderer and six dev error-page tests passed.

### AUD-0047-F05: Code-to-reason round trips leave message helpers with unreachable arms, one of them for an unproduced reason

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed with correction - narrowed to the deferred-feature part: deferred_feature_static_message keeps a dead NamedFeature arm (mod.rs:1184) and DeferredFeatureReason::GenericReceiverMethod has no producer outside its codec; the template-structure, loop-header and generic-parameter parts are inside the syntax-migration exclusion and are now marked as evidence only.

#### Evidence

Several renderers rebuild a full reason enum from the stored code, special-case some codes themselves, and pass the rest to a `*_message` helper that matches on the reason. The helper must then keep arms for cases its only caller never passes.

- Out of scope for this sweep (verifier note: generic parameter lists are declaration-header syntax that the migration rewrites; kept as evidence only): `render/mod.rs:372-409`. `invalid_generic_parameter_message` handles `InvalidToken` itself (`383-388`). `invalid_generic_parameter_static_message`, whose only caller is `mod.rs:381`, still carries `InvalidToken { .. } => "Invalid generic parameter token."` (`407`).
- `render/mod.rs:1156-1216`. `deferred_feature_message` returns early for `NamedFeature` (`1160-1162`). `deferred_feature_static_message`, whose only caller is `mod.rs:1164`, still carries `NamedFeature { .. } => "Deferred feature."` (`1184`).
- `render/mod.rs:1200-1202` renders `DeferredFeatureReason::GenericReceiverMethod`. No production code constructs that variant (search outside `compiler_messages/` finds only the family codec at `families/names_declarations.rs:395,413`). Its text duplicates the live `InvalidReceiverDeclarationCode::GenericReceiverType` message at `render/declarations.rs:634-637`, which `ast/type_resolution/signatures.rs:357` does produce.
- Out of scope for this sweep (verifier note: template heads/slots and loop-header statement parsing are syntax-migration targets, so the two bullets below are kept as evidence only and are not part of the filed finding): `render/templates.rs:452-586` `invalid_template_structure_message` has one caller, `render_invalid_template_structure` (`templates.rs:640`, `658`). That caller intercepts five codes first (`597-653`), yet the helper keeps arms for all five:
  - two `compiler_bug!` arms (`482-487`, `499-504`)
  - `BuilderRootSlotNotRegistered` static text (`573-575`) that differs from the live message at `674-676`
  - `InvalidMarkdownSectionMarker` and `DuplicateMarkdownSectionMarker` text (`576-581`) that is copied verbatim at `626` and `633`
- `render/syntax.rs:852-857`. `invalid_loop_header_message` keeps a `compiler_bug!` arm for `CollectionSourceNotCollection`, which `render_invalid_loop_header` handles before calling it (`syntax.rs:913-929`).

#### Counter-explanation tested

Exhaustive matches are a Rust requirement, and a `compiler_bug!` arm documents an invariant. That defends the `compiler_bug!` arms only while the helper takes the full reason. It does not defend:

- arms that carry real prose the caller never uses (`mod.rs:407`, `1184`, `templates.rs:573-581`)
- text copied between helper and caller (`templates.rs:576-581` versus `626`, `633`)
- a rendered reason no producer creates (`GenericReceiverMethod`)

The template and loop-header families sit near the syntax migration. The duplication is structural, and deleting the dead arms is independent of any wording change.

#### Violated contract or cost

`AGENTS.md`: delete dead code, keep one owner per rule. Message wording for the Markdown section-marker reasons lives in two places, and the builder-root-slot reason has two different texts. A maintainer can edit the dead copy with no observable effect. The deferred variant keeps a schema code, a codec arm and prose alive for a path that cannot occur.

#### Root owner

`render/templates.rs`, `render/mod.rs` and `render/syntax.rs` for the helper shape. `DeferredFeatureReason::GenericReceiverMethod` itself is declared in `diagnostics/reasons.rs` with its codec in `families/names_declarations.rs`.

#### Suggested correction

Non-authorising. Have each renderer match on the stored code, or pass the helper only the unit subset it handles, so the special-cased arms disappear. Delete the copied Markdown texts from the helper and the dead `InvalidToken`/`NamedFeature` arms. Confirm `DeferredFeatureReason::GenericReceiverMethod` has no producer, then delete the variant, its code, its codec arms and its render arm together.

#### Fix scope and preserved invariants

In-scope after verification: `render/mod.rs` (`deferred_feature_static_message` dead `NamedFeature` arm and the `GenericReceiverMethod` arm), plus `reasons.rs`, `reason_keys.rs` and `families/names_declarations.rs` for the variant deletion. The `render/templates.rs`, `render/syntax.rs` and generic-parameter parts are deferred until after the syntax migration. Reachable messages and stable codes for live reasons stay unchanged. Retiring a stable code must follow the schema's stable-code rules (codes are not repurposed).

#### Required validation

Family render tests and registry/all-code iteration tests (the schema's all-code coverage will notice the deleted code). Run integration cases for deferred features and template structure.

#### Linked findings

AUD-0047-F06.

### AUD-0047-F06: Most family renderers only forward to a single-caller `*_message` helper

- State: `candidate`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - a structural re-count found 72 of 133 family renderers that only wrap a *_message call with empty guidance (report says 73 of 136), 49 of 82 pub(crate) *_message helpers have one production reference, none is used outside render/, and guidance: Vec::new() appears 125 times.

#### Evidence

- There are 136 `render_*` family entry points in `render/*.rs`. For 73 of them, the whole body is `RenderedPayload { message: <x>_message(<view fields>), guidance: Vec::new() }`. A structural match over `render/*.rs` found these. Examples:
  - `payload.rs:772-783` (`render_trait_name_used_as_type` → `trait_name_used_as_type_message`, single caller)
  - `import_config.rs:1192-1210`
  - `control_flow.rs:97-108`
  - `syntax.rs:640-651`
  - `borrow.rs:410-431`
  - `mod.rs:1264-1285`
- Of the 82 `pub(crate) fn *_message` helpers, 49 have exactly one production reference, the matching `render_*` fn. Most others are shared only between sibling render helpers. No `*_message` helper has a production reference outside `render/`, so their crate visibility and the `pub(crate) use <file>::*` glob re-exports at `mod.rs:32-43` serve only tests that call helpers directly:
  - `invalid_config_message` (9 test references)
  - `explicit_source_extension_message` (3)
  - `dependency_namespace_used_as_value_message` (2)
  - `compile_time_evaluation_error_message` (`ast/const_eval/tests/constant_folding_tests.rs:4309-4378`)
  - `unsupported_operator_types_message` (`compiler_messages/tests/type_rendering_tests.rs:573`)
- `RenderedPayload` has no constructor. `guidance: Vec::new()` is written out 125 times.

#### Counter-explanation tested

Splitting "decode facts" from "write prose" can be useful. Where the helper is non-trivial and the renderer does real decoding (`render_invalid_choice_variant`, `render_unsupported_operator_types`, `render_invalid_trait_conformance`), the split earns its place, and those are not counted. For the 73 counted forwarders the renderer does no decoding beyond reading view fields, so the helper adds a navigation step, a second signature to keep in sync and a crate-visible API. Direct test calls on helpers are implementation-shaped coverage that `testing.mtf` steers towards rendering the family.

#### Violated contract or cost

Style guide: avoid "forwarding helpers... whose main effect is another navigation step" and keep the smallest visibility. Each forwarder pair doubles the parameter list to maintain, and the glob re-exports make every helper crate-visible. This is a maintenance cost, not a correctness risk. It is ordered last for that reason.

#### Root owner

`render/**` family files.

#### Suggested correction

Non-authorising. For the forwarder pairs, inline the prose match into the `render_*` function, or make the helper private and drop the wrapper. Add a `RenderedPayload::message(String)` constructor for the no-guidance case. Narrow helper visibility to `pub(super)` or private, and move direct helper tests to family render tests. Do this per file and keep non-trivial splits.

#### Fix scope and preserved invariants

`render/**` and the listed tests. Rendered text and family dispatch stay unchanged.

#### Required validation

`cargo check`/`clippy` (visibility), family render tests and the moved test assertions.

#### Linked findings

AUD-0048-F03 (the boilerplate doc comments on these forwarders). AUD-0047-F05.

### AUD-0047-F07: The direct-special-file message re-derives the config file name from rendered path text

- State: `closed`
- Kind: `Redundancy`
- Verification: confirmed (2026-12, independent verifier) - special_file_name_from_path splits rendered display text on '/' while the message hard-codes @config.moth, every producer has already established the config target from typed data, and the extensionless-key producer in module_namespace/mod.rs:970-979 can reach the vague 'special file' fallback.

#### Evidence

- `render/payload.rs:1113-1124` `direct_special_file_import_message` calls `special_file_name_from_path` (`render/mod.rs:1360-1373`). That function renders the `PathId` to portable display text, splits it on `'/'` and tests the last segment with `file_name_is_config_file`. It returns `CONFIG_FILE_NAME` or the fallback `"special file"`.
- The same message then names `` `@config.moth` `` unconditionally (`payload.rs:1122`). The comment at `payload.rs:1119-1120` and doc at `mod.rs:1357-1359` both state the family covers only the config source.
- All five producers emit the family only after establishing the config target from typed data:
  - `paths/dependency_resolution.rs:82-88`
  - `paths/path_resolution.rs:322-327`
  - `headers/binding_environment/diagnostics.rs:81-86`
  - `build_system/create_project_modules/module_namespace/mod.rs:970-979`
  - `build_system/create_project_modules/discovery_traversal.rs:825-831`
- When the authored spelling is not literally `@config.moth`, the fallback fires and the message reads "Cannot depend directly on 'special file' via '...'".
- A similar display-text parse picks the stem for `invalid_namespace_default_name_message` (`import_config.rs:677-680`, `rsplit('/')`, `starts_with('@')`).

#### Counter-explanation tested

Naming the file from the authored path might help when several special files exist. The family is documented and produced for the config file only, and the message hard-codes that name anyway. The string parse might be needed because the renderer lacks path components. `DiagnosticRenderContext` already resolves components through `PathTable::resolve_components` (`context.rs:73-85`), so the last component is available as a `StringId`.

#### Violated contract or cost

`AGENTS.md` path rule: never compare with display text. Here a filename check runs on rendered portable text. The work is also redundant: the producer already proved the fact, and the helper's only effect is either repeating `@config.moth` or substituting a vague placeholder. A dedicated test (`compiler_messages/tests/display_messages_tests.rs:40-75`) maintains the redundant branch.

#### Root owner

`render/mod.rs` / `render/payload.rs`.

#### Suggested correction

Non-authorising. Render the family with `CONFIG_FILE_NAME` directly and the authored path text. Delete `special_file_name_from_path` and its test. Where a renderer genuinely needs a path's last component (`invalid_namespace_default_name_message`), read it from the path table rather than splitting display text.

#### Fix scope and preserved invariants

`render/mod.rs`, `render/payload.rs`, `render/import_config.rs` and the test. The authored path text stays in the message. Wording changes only where the vague fallback appeared, which is a diagnostics improvement under the preservation contract.

#### Required validation

Import diagnostic integration cases for `@config.moth` dependencies and the display-messages tests.

#### Linked findings

None.

#### Resolution 2026-12-03

The config-only family names the reserved config file directly, preserving the authored path. The extensionless route unit test and the exact direct_config_dependency_rejected CLI case passed.

## Checked and clean

- `render/suggestions.rs`: the only edit-distance and closest-name implementation in `src`/`crates`/`xtask`. All "did you mean" renderers (`calls.rs:85`, `calls.rs:822-830`, `mod.rs:1006`, `payload.rs:904`, `declarations.rs:746-779`, `control_flow.rs:403`) call it.
- `render/paths.rs`: the single owner of display relativisation and `file:` URL encoding. There are no parallel helpers. It uses `portable_path_text` as the path rule requires.
- `render/infrastructure.rs`: one owner of class introductions, the issue URL, the infrastructure code and guidance lines, consumed by terse, dev-server and `display_messages.rs`. Per-view cause layouts differ as the authority's view table requires.
- `render/subject.rs`: one record seam. Dispatch goes through the schema row's `render` pointer, with no parallel renderer match.
- `render/constraints.rs`, `render/borrow.rs`: no duplicated rules beyond `AUD-0045-F05` (place conversion), which is linked rather than refiled.
- Choice-variant and match-pattern lists share `format_available_variants_hint` (`mod.rs:973-989`). `available_fields_hint` (`calls.rs:833-846`) and the known-parameter list (`calls.rs:86-90`) produce intentionally different user-visible text, so the code is not equivalent and is kept local.
- `DiagnosticRenderContext` test-only states (`Fork` variant, `Option` identity and path fields, `context.rs:60-135`): production always builds through `for_report` or `with_frozen_identity`. These states exist for about 80 unit-test contexts that render without a frozen identity, so retention wins. The stale doc comment is filed as AUD-0048-F02.
- `render_unknown_name` and `render_value_used_as_type` (`declarations.rs:787-817`) have identical bodies over different typed views. Merging needs a shared view type, which adds more than it removes. Kept.
- Trivial local duplication, not filed: the `backtick_name` closure in `calls.rs:302-305` repeats the file's own `backtick_name` fn (`calls.rs:782-789`). The `--input argument position` suffix is built three times in `import_config.rs:121-157`.

## Limitations

- No builds or tests ran. Reachability rests on text search across `src`, `crates` and `xtask`. Macro-generated callers were checked through the family schema rows where relevant (`families/imports.rs:489-491`).
- Message wording in `render/syntax.rs` and template-head/directive prose in `render/mod.rs:428-647` was excluded by assignment and not judged.
- Excluded because of the syntax migration (lead only): `render/mod.rs:632-638` hard-codes a "Known directives include ..." guidance list. The style-directive registry already produces a supported-directive list for the unknown-directive family (`style_directives/registry.rs:50-67`, consumed via `tokenizer/lexer.rs:1639` and `render/syntax.rs:288-305`). These are two lists of directive names that can drift. The registry and directive specs are migration targets, so this is reported as an incidental lead to recheck after migration.
- `render/templates.rs` compile-time evaluation prose (`146-365`) belongs to the const work and was read only for structure.
- `render/tests/**` was not audited.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened every cited path and line range for F01-F07, re-ran whole-repo searches for `InvalidFallibleHandlingReason::message` and `unit_reason`, `display_line_number`/`display_column_number`, `escape_html`, `GenericReceiverMethod`, `special_file_name_from_path` and its five producers, and re-counted the renderer forwarders and `*_message` helper references with a structural script. Checked AUD-0039-F03 and AUD-0045-F05 for overlap and the sweep's syntax-migration exclusions.
- Result: 4 confirmed (F01, F04, F06, F07), 3 confirmed with correction (F02, F03, F05; F05 narrowed to its deferred-feature part because the template, loop-header and generic-parameter parts fall inside the syntax-migration exclusion), 0 rejected.
- Limitation: static verification only. No builds or tests were run, and the forwarder counts come from a text-pattern script, not compiler output.
