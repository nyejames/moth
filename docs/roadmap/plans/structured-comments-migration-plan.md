# Structured documentation and TODO comments

**Goal:** Replace `$doc` and source `$todo` with structured code comments and a template TODO. Reuse the existing compile-time text construction and discard owners. Keep documentation out of executable work.

**Contract:** [Constraint contracts and structured comments](../../constraint-and-structured-comments-design.md), sections 1 and 6. Preserve the rest of the [template](../../docs/templates/template-basics.mtf), [directive](../../docs/directives/directives.mtf) and [comment](../../docs/language-overview/comments-and-naming.mtf) contracts.

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Queued | Activation pending | Delivered coordinated bracket/template and source attachment grammar | Inventory current documentation and note owners, then migrate together |

This work is independent of new constraint proof semantics. The roadmap sequences it after the constraint migration to avoid simultaneous edits to the shared source-attachment owners. Consume the delivered parser and attachment shapes. No new formatter, arbitrary comment language, file role, task index, proof feature or template semantics.

## 1. Inventory and lexical boundary

- [ ] Read AGENTS.md and the relevant canonical syntax, source/token/diagnostic layout, template, metadata, testing and validation authorities. Establish the actual integrated baseline and existing `$doc`, `$todo`, `$note` and comment/highlighter fixtures. Inventory all authored spellings including `--[` used to disable source.
- [ ] Reuse the existing line-comment lexer in `src/compiler_frontend/tokenizer/lexer.rs` and ordinary balanced bracket/head/body modes. In code mode, recognise exact adjacent `--[` at the start of a logical line after indentation and retain the authored structured comment with its source-owned range and opener. A normal or trailing `--` comment remains a line comment. Do not search raw text for brackets or introduce a second template scanner.
- [ ] Keep nested delimiters, quoted data, raw formatter bodies, .mtf text and embedded language profiles under their current mode owners. End at the matching closer, preserve byte spans/CRLF/Unicode and diagnose malformed input with the owning opener. Reject trailing code on the logical comment line. Internal blank lines are content. Check the current token-size and source span invariants.
- [ ] Add template `$todo` to the existing compiler-owned discard mechanism. Reuse `TemplateBodyMode::DiscardBalanced` and the existing `$note` validation/placement owner rather than storing discarded text as an expression or TIR value. The context distinguishes permitted nested TODO and standalone structured TODO from illegal standalone template values. Do not broaden `$note` placement or parse/evaluate the skipped body. No dependency paths or runtime work from the skipped text.

## 2. Attach and fold metadata

- [ ] Use the shared retained header and statement attachment owners (`headers/file_parser.rs`, `style_directives/source.rs`, `ast/statements/body_dispatch.rs` or their integrated replacements). Attach documentation to the immediate eligible declaration, including existing eligible local declarations, across its modifiers and ordinary comment-only lines. Distinguish an initial standalone file document from an initial attached declaration document by the agreed blank-line/EOF boundary. Standalone TODOs do not interrupt an otherwise contiguous attachment run or count as a declaration or file document. Reject duplicate, missing or invalid targets rather than scanning ahead. A standalone TODO requires no target and produces no documentation.
- [ ] Reuse the old compile-time String operand semantics and ordinary template construction/folding, with the same declaring scope, source ordering and resource-text restrictions. A completed document must not be an unresolved helper, builder slot, runtime value or executable fragment. Preserve ordinary formatter choices and eligible compile-time references; do not use target parameter/body scope or invent a documentation-specific evaluator.
- [ ] Integrate retained evaluated-document dependencies with existing structural graph and local ordering owners. Keep graph membership distinct from runtime output liveness. A discarded TODO contributes no dependency. Evaluated documentation's source inputs invalidate its document, but documentation alone adds no runtime asset demand. Preserve the current no-partial-publication and failure-lane rules.
- [ ] Reuse the existing `AstDocFragment`/module compiler metadata and documentation fingerprint owners. Extend the target identity to distinguish file documentation only where a real consumer needs it. Use a stable source identity, not a fake declaration or a donor-local ID on a public interface. Do not retain both old and new document records, TIR or a second metadata registry. Comments and TODOs never enter HIR, entry fragment assembly or semantic callable identity.
- [ ] Remove source `$doc` and `$todo` registration, operand/target variants, old folding paths and obsolete diagnostics once their consumers move. Preserve remaining modifier contracts and remove generic operand handling only where it is no longer used. Retire old grammar with ordinary diagnostics, not a compatibility adapter.

## 3. Migrate and verify

| Contract | Required controls |
| --- | --- |
| Recognition | Exact `--[`, `-- [`, ordinary/trailing comments, multiline nesting, quoted closing bracket, missing closer, trailing code and CRLF/non-ASCII spans. Raw text and embedded languages keep their bytes. |
| Documentation | Ordinary and Markdown bodies, nested compile-time templates/expressions, eligible local declaration, export/fast-mode attachment, invalid target, duplicate, detached comment and initial file documentation versus immediately attached declaration. EOF file document, intervening TODO comment, internal blank lines and duplicate file documentation. |
| Const/graph | Existing allowed dependency and ordering cases, nonconstant/runtime-only and unresolved helper rejections, no accidental builder slot or runtime fragment. Edit only docs and check the appropriate metadata/fingerprint change without a callable contract change. |
| TODO | Standalone structured TODO, nested in ordinary template and docs, balanced invalid/unknown code inside discarded content, no evaluation/dependency/output/type evidence. Invalid head combinations, missing closer and direct standalone bracket value/fragment reject. Existing `$note` child-only policy remains. |
| Migration | Old directives reject. Source disabling comments insert a space. Real rendered docs and metadata preserve intended text; comments don't make an entry or change facade/const/runtime placement. |

- [ ] Migrate authored examples, fixtures, generator inputs, packages, scaffolds and executable docs by meaning. Update the Moth highlighter (`ast/templates/styles/moth_scanner.rs` and existing code formatter owners) and editor comment command/grammar if present. Keep normal line commenting safe for bracket-led code and other language profiles unchanged.
- [ ] Transfer permanent rules into comments/naming, directives, template directives, template basics, entry runtime and relevant documentation/tooling references, cheatsheet, compiler metadata and source preparation sections, language routing and progress. Remove superseded references to the old documentation/TODO forms except labelled historical evidence and deliberate negative fixtures.
- [ ] Run focused lexer/template/attachment/metadata tests, real compile-time and entry-output fixtures, affected highlighting/editor tests and the documentation build. Check exact source spans and output, including absent runtime dependencies. Verify ordinary comment-heavy files have no extra parsing or retention work. Review shared source layout and bounded nested discard.
- [ ] Complete applicable integration/merge validation and independent Slice review. Record unrun checks, update actual progress and affected audit staleness, remove obsolete code and retire this plan and its roadmap entry in the completion commit.

**Completion:** one structured code documentation form, one template TODO discard mechanism, unchanged ordinary comment and template semantics, file/declaration metadata with no runtime fragments and no surviving source `$doc` or `$todo`.
