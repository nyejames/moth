# AUD-0048: Diagnostic rendering comments

- State: `complete`
- Kind: `Comments`
- Area: `frontend.compiler_messages.render` - diagnostic rendering in `src/compiler_frontend/compiler_messages/render/**`: render context, record seam, family prose, terminal, terse, dev-server and infrastructure views
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `Static inspection at 4d054da6 (const-foundation branch tip). No CI check runs recorded for this revision; no builds or tests run during this audit. Comment claims were checked against current code and repository-wide text search. Comments inside per-message syntax wording that the syntax migration will rewrite were excluded by assignment.`

## What was inspected

Production files read in full, including every module header, doc comment and inline comment:

- `render/mod.rs`, `payload.rs`, `context.rs`, `subject.rs`, `suggestions.rs`, `paths.rs`, `terminal.rs`, `terse.rs`, `dev_server.rs`, `infrastructure.rs`, `constraints.rs`, `borrow.rs`, `templates.rs`, `calls.rs`, `declarations.rs`, `control_flow.rs`, `import_config.rs`.
- `render/syntax.rs`: lines 1-330 in full. Lines 330-1048 read with string-literal prose lines filtered out, so all comments, doc comments and code structure were read and message wording was not.

Doc comments on `render_*` functions were also counted with a script over `render/*.rs`. The counts below come from that pass.

Context read to verify comment claims (not audited): `diagnostics/reasons.rs:1717-1871`, `diagnostics/families/choices_control_flow.rs:475-550`, `diagnostics/families/names_declarations.rs:600-640`, `compiler_messages/display_messages.rs:1-80`, `compiler_messages/compiler_bug.rs:60-70`, `source/frozen_identity.rs:215-240`, `diagnostic_types/type_display_snapshot.rs:40-70, 306-336`, `ast/tests/type_resolution_tests.rs:430-440`. Test files were consulted only through search hits.

## Authorities read

- `AGENTS.md`, `docs/developer-docs/style-guide/style-guide.mtf` (full, including `Comments as reading landmarks` and `Code style and organisation` rules for `mod.rs`).
- `docs/roadmap/audit-guide.md`, `docs/roadmap/audits/README.md`, `docs/roadmap/audit-kinds/comments.md`.
- `docs/compiler-data-layout-design.md`: opening authority text, `Design goals` item 6, `Compact diagnostic architecture > Drafts, compaction and frozen report views`, `Single diagnostic schema authority`, `Diagnostic type-display snapshots`, `Frozen render context and cloning policy`, `Current diagnostic and failure transport`, `Current implementation map`.
- `docs/compiler-design-overview.md`: opening authority text, `Architectural invariants`, `Diagnostics and deterministic identity`.

## Existing findings and active plans checked

- `docs/roadmap/audit-log.md`: no row for this area. No earlier Comments audit of render in `completed_audits_log.md` or `closed_audits/`.
- `docs/bug-reports.md`: no render comment entry.
- `AUD-0047` (Redundancy, same area): F01 and F06 explain why some comments below are wrong or noisy. Comment-only fixes here do not depend on those findings, but F03 disappears naturally if AUD-0047-F06 is implemented.
- `AUD-0045`/`AUD-0046` exclude `render/**`.

## Findings

### AUD-0048-F01: Render entry-point headers misstate where prose lives and give no module map

- State: `closed`
- Kind: `Comments`
- Resolution: Updated the renderer module map and the context header to identify schema decoding, family prose, display resolution and shared infrastructure presentation.
- Verification: confirmed with correction - the mod.rs 'only normal place' claim is contradicted by the reasons.rs prose reached from control_flow.rs:179-183, payload.rs holds 37 renderers and no dispatch, and context.rs holds label prose, caret geometry and family renderers beyond its header; the dispatch citation was corrected from subject.rs:225-232 (file has 89 lines) to subject.rs:80-88.

#### Evidence

- `render/mod.rs:1-5` is the entire module documentation for a 16-file module. Its only structural claim is that render is "the only normal place where those facts become prose". It does not name the files, the flow (`DiagnosticSubject` → schema row `render` fn → `RenderedPayload` → terminal, terse or dev-server view), the separate infrastructure lane (`infrastructure.rs`) or exclusions. The claim is false today. Unit-code fallible-handling prose is written in `diagnostics/reasons.rs:1717-1871` and reached from `render/control_flow.rs:179-183` (see AUD-0047-F01). `mod.rs` itself holds about 1,300 lines of family renderers (`98-1373`), which the header does not mention.
- `render/payload.rs:1-5` claims the file "owns the primary message and optional guidance for every structured diagnostic payload" through "one dispatch path". Payload.rs holds 37 of 138 renderers. The others live in `mod.rs`, `calls.rs`, `declarations.rs`, `syntax.rs`, `import_config.rs`, `control_flow.rs`, `templates.rs`, `borrow.rs`, `constraints.rs` and `context.rs`. The dispatch path is the schema family row's `render` pointer called from `DiagnosticSubject::payload` at `subject.rs:80-88`, not anything in `payload.rs`.
- `render/context.rs:1-6` describes "the render-boundary lookup context plus token/name spelling helpers". The file also owns:
  - label prose for every `DurableLabelMessage` (`270-384`)
  - caret and tab display geometry (`397-497`)
  - label resolution (`235-268`)
  - family message and render functions (`649-718`)

#### Counter-explanation tested

The data-layout `Current implementation map` lists the files, so a reader could look there. It lists names only, not roles, and the style guide requires `mod.rs` itself to "explain structure and data flow and state what the module owns, important exclusions". The "only normal place" wording might mean "intended", but it is phrased as a current ownership fact, and a reader editing fallible-handling wording would trust it and miss `reasons.rs`.

#### Violated contract or cost

Style guide `Code style and organisation`: "A reader should understand the module's responsibilities and important files by opening `mod.rs` first." `Comments as reading landmarks`: keep comments aligned with the current design. A new reader cannot find which file owns a family's prose or which seam the views share without grepping, and the false ownership claims point them away from live prose.

#### Root owner

`render/mod.rs`, `render/payload.rs`, `render/context.rs` headers.

#### Suggested correction

Non-authorising. Rewrite `mod.rs` documentation as a short map:

- subject and context as the record seam
- per-family prose files and what each groups
- the three output views
- the infrastructure-failure lane
- path display helpers

State the one exception to render-owned prose until AUD-0047-F01 removes it. Narrow `payload.rs` and `context.rs` headers to what each file actually holds. A fix that also moves code is AUD-0047's or a Style task's concern.

#### Fix scope and preserved invariants

Comment-only, in three files. No code change.

#### Required validation

`cargo doc`/`clippy` unaffected. Check each sentence against the current file list and the schema dispatch in `subject.rs`.

#### Linked findings

AUD-0047-F01.

### AUD-0048-F02: Four doc comments state facts the code contradicts

- State: `closed`
- Kind: `Comments`
- Resolution: Corrected the EOF, token-spelling, test-path-fork and namespace facts against their current implementations and tests.
- Verification: confirmed (2026-12, independent verifier) - all four contradictions reproduce: the EOF helper returns two different texts (payload.rs:371-382), token_kind_name has only render/ callers, the Fork variant and with_path_fork are cfg(test) while production uses for_report/with_frozen_identity, and namespace_kind/member_role are read only by test assertions besides the `let _` at declarations.rs:742.

#### Evidence

1. `render/payload.rs:385-386` (`render_unexpected_end_of_file`) says "the reason text is the same regardless of whether the parser named a delimiter". The helper it calls returns different text in the two cases: "Unexpected end of file, expected '{d}'" versus "Unexpected end of file" (`payload.rs:375-382`).
2. `render/context.rs:588-593` (`token_kind_name`) says it gives one spelling "across terminal, terse, dev-server, and contextless compiler-error fallback". There is no contextless fallback. Every caller is a family message helper in `render/` (`context.rs:654-668`, `mod.rs:386`, `declarations.rs:195-244`, `syntax.rs:348-354`), and repository search finds no other use.
3. `render/context.rs:60-64` (`DiagnosticPathContext`) says "Mutable frontend diagnostics use a module-local fork; diagnostics retained past a merge use the frozen path table". The `Fork` variant and `with_path_fork` are `#[cfg(test)]` (`context.rs:67-68`, `125-129`). Every production render context is built through `for_report` or `with_frozen_identity` (`context.rs:111-123`, `compiler_bug.rs:66`), so production never renders through a fork.
4. `render/declarations.rs:740-742` says "Kind and role are stored for structured consumers" before discarding `facts.namespace_kind` and `facts.member_role`. No production code reads either field. The only readers are test assertions (`ast/tests/type_resolution_tests.rs:437-438, 506, 635`). The `let _ =` exists to keep the facts used.

#### Counter-explanation tested

- Item 1 could mean that the reason category is the same. The sentence says "reason text", and the rendered text differs.
- Item 2 may describe a fallback that once existed. That still makes it stale.
- Item 3 may describe a supported mode for tests. The comment presents it as the production split and gives no hint that it is test-only.
- Item 4: tests are structured consumers in a loose sense. A reader would still infer a tooling or LSP reader exists and be wary of removing the facts, and none does.

The type-level `#[cfg(test)]` gates and the call sites are the evidence that the code contradicts the comments.

#### Violated contract or cost

Style guide: "Keep comments aligned with the current design when code moves or behaviour changes. Remove stale comments." Each item invites a wrong edit:

- assuming EOF wording is uniform
- searching for a non-existent fallback caller
- preserving a fork path in production refactors
- keeping test-only facts for an imagined consumer

#### Root owner

`render/payload.rs`, `render/context.rs`, `render/declarations.rs`.

#### Suggested correction

Non-authorising.

1. Delete or correct the EOF `WHY` line.
2. Drop "contextless compiler-error fallback".
3. Say the fork variant exists for unit tests that render without a frozen identity, and that production renders through the frozen path table only.
4. Say the facts are retained for test assertions, or route their removal to a Redundancy decision on the family.

#### Fix scope and preserved invariants

Comment-only, in three files.

#### Required validation

Confirm with search that no production `DiagnosticPathContext::Fork` construction or `namespace_kind`/`member_role` read has appeared before editing.

#### Linked findings

None.

### AUD-0048-F03: Boilerplate WHAT/WHY doc comments on forwarding renderers restate the call they make

- State: `closed`
- Kind: `Comments`
- Resolution: Removed forwarding comments that repeated the delegated call. Retained explanations of source identity, decoding, ordering and diagnostic policy.
- Verification: confirmed (2026-12, independent verifier) - 84 renderer doc blocks carry a WHY line and the spot-checked examples (payload.rs:773, mod.rs:1312, import_config.rs:1085, syntax.rs:641/985, control_flow.rs:98, calls.rs:866, payload.rs:226) only name the helper the one-call body invokes or state an unrelated fact.

#### Evidence

- Of 138 `render_*` functions, 105 carry doc comments and 84 of those have a `WHY:` line. In 38 of the 84, the `WHY:` only names the `*_message` helper the body calls and says the stored facts are its input. Examples:
  - `payload.rs:772-773` "WHY: `trait_name_used_as_type_message` owns the message text."
  - `mod.rs:1311-1312` "WHY: `invalid_html_slot_contribution_message` owns both substitutions."
  - `import_config.rs:1084-1085` "WHY: `namespace_type_value_misuse_message` owns all six expected/found combinations."
  - `syntax.rs:640-641`, `681-682`, `729-730`, `795-796`, `984-985` "WHY: the compact view/row carries the reason `<helper>` consumes."
  - `control_flow.rs:97-98`
  - `calls.rs:865-866`
- Others narrate trivia or add a fact unrelated to rendering, for example `payload.rs:225-226` "WHY: its label is stored separately from its message facts." on a renderer that never reads labels.
- The function bodies are 5-10 lines that call exactly that helper with exactly those view fields (AUD-0047-F06 counts 73 such forwarders), so the comment adds nothing the signature and one call do not show.

#### Counter-explanation tested

The style guide is "comment-positive", and a uniform WHAT/WHY on every family entry could aid scanning. The same guide says not to "repeat a descriptive name or paraphrase a clear signature" and to add intent comments to "important structs and complex functions... not small helpers". Several renderers carry WHY lines with real non-local intent and should stay:

- `payload.rs:968-974` (root-local declaration naming)
- `templates.rs:68-72`
- `calls.rs:200-205`
- `context.rs:430-438` (caret geometry)

This finding targets only the restating subset.

#### Violated contract or cost

Style guide `Comments as reading landmarks`: comments must explain non-local intent and not restate the code. The noise hides the comments that matter, and every helper rename leaves a stale name in a doc comment that the compiler does not check. Several already name the wrong concept, such as "row" versus "view" versus "record" for the same input.

#### Root owner

`render/**` family files.

#### Suggested correction

Non-authorising. Delete `WHAT`/`WHY` doc lines on renderers whose body is a single forward. Keep a doc comment only where the renderer decodes, selects guidance, reads labels or string lists, or has an ordering or fallback rule. If AUD-0047-F06 inlines the forwarders, delete these comments in that change.

#### Fix scope and preserved invariants

Comment-only across `render/**`. Comments carrying real intent, such as the examples above, must stay.

#### Required validation

Review the diff for removed comments that carried a constraint. No code change.

#### Linked findings

AUD-0047-F06.

## Checked and clean

- `render/paths.rs`: header and function docs accurately explain the display-root rule, RFC 3986 encoding, the `localhost` UNC exclusion and why URL encoding stays out of the build-system encoder. These match the code (`paths.rs:29-144`).
- `render/suggestions.rs`: threshold, tie-break and case policy documented at the single owner (`248-252`) match `ClosestNameFinder::consider`.
- `render/subject.rs`: header and method docs match the seam (one view per record, schema-row dispatch).
- `render/infrastructure.rs`: header and the `INFRASTRUCTURE_FAILURE_CODE` doc match its readers (dev-server, terse, `benchmarking/frontend.rs:638,739`, plus the integration test runner).
- `render/context.rs`: `ResolvedDiagnosticLabel` (`30-42`), `DiagnosticPrimaryPosition` (`44-59`), `line_text_or_empty_file_eof` (`386-395`), `expand_tabs_for_display` (`401-405`) and `caret_cells` (`430-438`) give accurate, non-local intent.
- `render/terminal.rs:211-215`: the explicit-root test helper documents why it exists.
- `render/dev_server.rs:189-190`: data-attribute code comment matches the authority's view table.
- `render/templates.rs`: comments at `68-72`, `154-155`, `218-220`, `374-377`, `394`, `418-420` and `131` explain real constraints and match the code.
- `render/calls.rs`: comments at `200-205`, `242-243`, `606-608`, `632-634`, `640-642`, `776-781` and `890-891` explain non-obvious choices accurately.
- `render/control_flow.rs:323-438` and `render/import_config.rs` helper docs are accurate. Module headers of `calls.rs`, `declarations.rs`, `control_flow.rs`, `import_config.rs`, `borrow.rs`, `constraints.rs`, `terminal.rs`, `terse.rs`, `dev_server.rs` and `templates.rs` are short but accurate for their contents.

## Limitations

- No builds or tests ran. "No caller" claims rest on text search of `src`, `crates` and `xtask`.
- Comments embedded in per-message syntax wording (`render/syntax.rs` prose, template-head and directive messages in `render/mod.rs:428-647`) were excluded by assignment.
- `render/templates.rs:146-365` (compile-time evaluation prose) belongs to the excluded const work. Its comments were read but not judged against the moving const design.
- `render/tests/**` was not audited.

## Verification

- Date: 2026-12, independent verifier.
- Scope: re-opened the module headers of `render/mod.rs`, `payload.rs` and `context.rs`, the schema dispatch in `subject.rs`, the four contradicted doc comments in F02 with whole-repo searches for `token_kind_name`, `DiagnosticPathContext::Fork`, `with_path_fork`, `namespace_kind` and `member_role`, and spot-checked the F03 examples plus the count of `WHY:` lines on `render_*` functions.
- Result: 2 confirmed (F02, F03), 1 confirmed with correction (F01, dispatch line citation), 0 rejected.
- Limitation: static verification only. No builds or doc generation were run.
