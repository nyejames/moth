# AUD-0195: Structural slot composition documentation

- State: `complete`
- Kind: `Documentation`
- Area: `frontend.ast.structural_slot_composition` - Phase 8B slot keyword grammar, slot loop V1 enforcement and the removal of child decoration across parsing, TIR, runtime plans, handoff, HIR and publication, with migrated packages, docs, editors and corpus.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `951aaebf9`. `just validate` passed with 8,947 library tests, 4,389/4,389 integration cases and a clean docs check. `just test-honesty-audit` passed. Clippy reports only two pre-existing lints in header tests. VS Code tokenization tests fail on the pinned VS Code version in this environment.

## What was inspected

Compared `9dcc0cff7` with `951aaebf9`. The boundary is the authored documentation of the Phase 8B change, from the grammar a reader writes to the claimed behaviour of local, stored and published templates. Checked the following surfaces, not unrelated claims in the same files:

- `docs/docs/templates/`: `@entry.moth`, `template-basics.mtf`, `template-slots.mtf`, `slot-loops.mtf`, the paired Basic slot pages, `template-control-flow.mtf` and `markdown-formatting.mtf`. Checked their counterparts under `docs/docs/template-directives/`: `@entry.moth`, `template-directives`, `slots` and `slot-loops` in both levels, plus the formatter default in `formatters.mtf`. Traced both new `slot-loops` section keys to `doc_level` in `docs/docs_styles/@package.moth`.
- `docs/docs/cheatsheet/{moth-language-cheatsheet,reserved-names-list}.mtf`, `directives/{overview,directives}.mtf`, `constants/const-templates.mtf`, `moth-templates/{template-scope,template-scope-basic,implicit-markdown,moth-template-files}.mtf`, `packages/core/html/html-helpers.mtf` and the style examples in `patterns/components/html-components{,-basic}.mtf`. Checked the template, slot loop, Core CSS and content-file rows of both progress matrices.
- The public interface, directive, template and TIR passages in `docs/compiler-design-overview.md`, root inserts in `docs/build-system-design.md`, the educational `templates-and-tir.mtf` page, template locators in `index.md`, construction layout in `docs/moth-formatter.md`, `editors/highlighting.md` and `editors/tree-sitter-moth/README.md`.

Implementation context, not a code audit: under `src/compiler_frontend/`, `ast/statements/loop_headers.rs`, `ast/templates/{create_template_node,template_head_parser/{head_parser,core_directives,control_flow_suffix},tir/{slot_layout,slot_composition/contributions,preparation,public_const_rebuild,handoff_materialization},template_slots/runtime_plan/sources}.rs`, `folded_template.rs` and `hir/hir_expression/templates/slot_application.rs`. Compared the Core HTML package and the docs table helpers with the examples. Checked Tree-sitter's `common/templates.js`, `query-src/template-highlights.scm` and `runtime/guests.cjs` for the documented syntax, captures and guest selection.

Used `tests/cases/manifest.toml` and the actual `expect.toml` assertions for `slot_loop_{local,publication,ordering,table,operations_rejected,runtime_wasm_rejected}`, `template_slot_keywords_retired_slot_rejected` and `template_retired_before`. Read the local and table case inputs, including `row.mtf`, for the ordinary-loop and Markdown controls. Assertions are existing evidence, not fresh executions of those cases.

## Authorities read

`AGENTS.md`, the audit guide, audit-kind index, Documentation checklist and report schema. The style guide's documentation rules, testing ownership and assertion guidance, validation guide's documentation and progress routes, full language cheatsheet and `docs/developer-docs/language/overview.mtf` routes to the detailed references above. The ordinary binding comparison uses `docs/docs/loops/collection-loops.mtf`. Read the compiler and build authority openings and invariants, their relevant handoffs and `docs/unified-bracket-construction-design.md` sections 10-12, 19-22 and 25. B11 separates argument grouping from element count. B22 specifies portable loop data rather than donor-local identities.

## Existing findings and active plans checked

Checked `audit-log.md`, `open-audit-findings.md`, `completed_audits_log.md`, prior documentation runs AUD-0167 and AUD-0188, `docs/bug-reports.md`, the roadmap's structural composition, loop expansion and builder constraints, the syntax plan's working rules, 8A decision, 8B and later syntax cutovers, and `evidence/structural-slot-loops.md`. Neither finding below has an existing tracker.

The stale `~[...]` in the compiler overview's stored-insert paragraph already has a bug-queue entry. Imported character inserts, captured donor sites, const calls in loop bodies and ordinary constant collection sources also have separate owners. The binding-free slot loop accepted by the compiler despite `template-directives/slot-loops.mtf:12-13` requiring an item is a source acceptance issue, referred to the correctness lane. It is not evidence for relaxing the reference.

## Findings

### AUD-0195-F01: Stored insert guidance equates one child with one element

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Distinguish one stored contribution from the number of elements it can splice.
- Kind: `Documentation`
- Severity: Medium

#### Evidence

`docs/docs/templates/template-slots.mtf:252-263`, **Stored named inserts**, says that when a named slot collects a collection, “each child supplies its own element”. The two scalar children in `pair` do produce `{a}{b}`. But a single child can also produce both iterations, or neither. This contradicts **Passing a collection to a slot** on the same page and **Supplying elements** in `templates/slot-loops.mtf`.

The following isolated `@entry.moth` passed `target/release/moth check ./tmp/aud195docs --terse` with no warnings. Changing the two `{a}{b}` expectations to `{ab}` failed the compile-time assertion with `MOTH-RULE-0053`.

```moth
cells #String = [loop from cell [String] |text|:{[text]}]
words #[String] = ["a", "b"]
no_words #[String] = []
pair #[String] = [in cell:[words]]
check #{actual String, expected String -> String:
    assert(actual is expected)
    return actual
}
first #String = check([cells:[in cell:[words]]], "{a}{b}")
second #String = check([cells:[in cell:[no_words]]], "")
third #String = check([cells:[pair]], "{a}{b}")
```

`tir/slot_composition/contributions.rs` routes the child and selects its contribution role against the receiver. `tir/slot_layout.rs` distinguishes the element and splice types. `folded_template.rs` retains `Member` and `Splice` separately from `InsertChild`.

#### Counter-explanation tested

“Element” might mean one routed argument, or the author might intend only the immediately following text example. The passage explicitly generalises to a collection slot and names a slot loop. Its iteration count is observable. An insert-specific one-member rule would disprove this finding, but both inline and typed stored inserts splice the list. Neither witness crosses the deferred imported-text boundary.

#### Violated contract or cost

B10-12 require routing before composition and distinguish presence, argument count and element count. Readers following this paragraph can predict the old child-decoration behaviour when deciding how many cells a row will contain.

#### Root owner

The general rule introducing the example in `docs/docs/templates/template-slots.mtf`, **Stored named inserts**.

#### Suggested correction

Say that each direct child remains a separate contribution. A `T` supplies one member of a `[T]` slot and a compatible collection splices its members. Keep the two-string versus grouped-text example and contrast it with one list child. Link to the existing slot loop explanation rather than repeating its full routing rules.

#### Fix scope and preserved invariants

Prose and example only. Preserve scalar grouping, empty supply, immediate receivers, projected helper boundaries and the distinction between local text inserts and imported typed inserts.

#### Required validation

Repeat the const assertions, including the empty list, and check the existing grouped example still shows `{ab}`. At the documentation checkpoint run `moth build docs --release` and inspect the Templates page and its slot loop link.

#### Linked findings

None. The queued imported text-insert limitation is not the cause.

### AUD-0195-F02: The implicit Markdown rule does not distinguish guards from inserts

- State: `closed`
- Disposition: Candidate accepted at triage, fixed and verified independently. Separate implicit Markdown on guards from insert routing.
- Kind: `Documentation`
- Severity: Medium

#### Evidence

`docs/docs/moth-templates/template-scope.mtf:78`, **Nested templates**, says any explicit directive overrides the Markdown default. `template-scope-basic.mtf:40`, `docs/docs/template-directives/formatters.mtf:4-7` and the `.mtf` row of `docs/docs/progress/packages-and-builders/@entry.moth:266` give the same rule. The cheatsheet groups `in`, `if from` and `loop from` under **Core template directives**. These heads do not all behave alike.

Checked the following single-line `.mtf` bodies through `@file.mtf` reads and compile-time string equality assertions in `@entry.moth`. `target/release/moth check ./tmp/aud195md --terse` and `target/release/moth check ./tmp/aud195guards --terse` passed for these inputs:

| Body | Asserted content |
|---|---|
| `[h1, $html:[in style:**bold**]X]` | `<h1 style="**bold**">X</h1>` |
| `[h1, $html:[in style, $md:**bold**]X]` | `<h1 style="<p><strong>bold</strong></p>">X</h1>` |
| `[[$html:[if from active:**bold**]]:[in active:]]` | `<p><strong>bold</strong></p>` |
| `[[$html:[loop from [String] \|cell\|:**bold**]]:[$raw:a]]` | `<p><strong>bold</strong></p>` |

The `style` payload isolates formatting, not recommended CSS. `template_head_parser/head_parser.rs` marks both a guard and an insert as explicit. `create_template_node.rs:1999-2028` lets an unformatted guard inherit the default but not an insert. An unformatted slot loop follows ordinary control flow. `editors/highlighting.md:26` and the Tree-sitter guest selector already state the distinction.

#### Counter-explanation tested

If “directive” means only a `$` form, both a bare guard and a bare insert should inherit Markdown. If it includes every structural form listed in the cheatsheet, neither should. The controls differ with the same surrounding `$html` and no formatter in either inner head. A uniform result or a local definition spelling out this exception would defeat the finding. Neither is present.

#### Violated contract or cost

The reference cannot predict which supplied text becomes HTML and which remains literal. A reader may inadvertently send markup to a text slot or expect unformatted insert text to receive emphasis.

#### Root owner

The `.mtf` nested-template default in `docs/docs/moth-templates/template-scope.mtf`, echoed by the formatter reference, Basic explanation and package progress row.

#### Suggested correction

Name the forms explicitly. Ordinary nested bodies, `if from` guards and slot loops inherit Markdown unless they choose a formatter. An `in` payload does not inherit it. Use `in name, $md` to request Markdown there. Keep one detailed explanation and point the shorter accounts to it.

#### Fix scope and preserved invariants

Only the nested formatting explanation and its summaries. Preserve the outer `.mtf` Markdown context, explicit formatter precedence, raw bodies, the child-only comment rule and existing compiler and editor behaviour.

#### Required validation

Recheck the four content constants, then run the documentation release-build gate and inspect the Moth template files, Template directives and package progress pages. Confirm the examples distinguish literal `**bold**` from rendered emphasis.

#### Linked findings

None. The queued Markdown code-span issue involves an empty splice, not default formatter selection.

## Checked and clean

- The new topic imports, `doc_level` keys and links between Templates and Template directives agree. The language index routes to both new detailed pages. The cheatsheet and editor captures distinguish reads, named inserts, presence and iteration. Retired names in the reviewed slot pages explain migration, not aliases. The formatter's preservation rule still applies to nested grouping and `[card:]`.
- The references agree on bare keys, per-occurrence defaults, immediate receiving applications, guard-only validation, explicitly empty supply and separate entry-root metadata. The compiler overview removes the wrapper-context overlay and keeps TIR local. The shared pattern retains a single body with lexical reads, reconstruction creates local bindings and the runtime handoff carries a typed source. HIR stages routed sources before replay.
- The progress rows distinguish HTML output from the runtime HTML-Wasm `MOTH-RULE-0064` refusal. The actual refusal assertion names `unsupported_backend_feature.non_empty_collections`. The Core helpers preserve position 1 for the header, `scope="col"` on header cells and ordered style inserts. The table fixture checks Markdown, grouping, one empty cell and exceptional markup. The phase decision and progress row keep steps and character sources deferred without excluding nested slot loops.
- The quoted local `pair`, `rows`, `ranking` and `list` examples checked together without errors or warnings. The Product example in `templates/slot-loops.mtf:106-117` uses the accepted Phase 10 declaration spelling. The current CLI reports `MOTH-RULE-0035` for `Product` before the field diagnostic, including when only the remedy is retained. Substituting the current Alpha declaration `Product = |name String, price I32|` produced the intended `MOTH-SYNTAX-0022` at the field and a clean check with the invalid declaration removed. The matrix explicitly identifies parenthesised declarations as pending. This is not a request to reinstate Alpha grammar in the language reference.

## Limitations

Coverage is of the changed structural slot documentation contracts, not every mechanical migration of a page header, the entire syntax plan or other audit kinds. Source navigation and selected quoted examples were checked, not every listing or generated page. The assertions above used the existing release CLI and disposable inputs, since a docs check alone does not compile listed code. A separate attempt to supply `["a"]` directly in the `.mtf` inline loop control hit the ordered raw-text diagnostic `MOTH-SYNTAX-0022`. The explicit `$raw` child isolated the loop body from that input formatting. No build, suite, browser rendering or editor host test was run for this audit. The baseline gate results above were supplied by the phase owner.

## Resolution and verification

Eleven const assertions passed and the deliberately grouped negative control failed. VerifyProseExit checked the prose against dispatch, routing and the grouped example. The release build produced 95 files. The Templates and Template directives pages link to each other’s slot loops section. The stored insert example shows `{a}{b}`, `{ab}` and `{a}{b}`. Moth template files distinguishes literal `**bold**` from `<p><strong>bold</strong></p>`, and package progress distinguishes guards from inserts. Final integration: `c2e9ce55b8`. See the [completed audits log](../../completed_audits_log.md) for gate results and exclusions.
