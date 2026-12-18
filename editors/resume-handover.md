# Editor support: resume handover

## Current closeout review - 41da606857

This section supersedes the work queue below. The original R01-R10 review is historical evidence, not a list to execute again. Read the Resume R2-R6 sections and final review in [pre-activation-progress.md](pre-activation-progress.md) first. The prior agent qualified the final implementation in a clean clone. This follow-up is a source review of that pushed tree, not a new executable qualification. No production changes were made in the review commit. Independent subagents and the pinned native/editor toolchains were unavailable to this reviewer.

The lead accepts Zed's upstream paint clipping defect as non-blocking for preparation and intends to pursue its upstream patch separately. The named TextMate limitations are also accepted. Linux, Windows, Code web and remote qualification are deferred. Do not reopen those items, pursue publication, or change the support claim. Keep stock Zed's exact remaining limitations visible. Neither a completed preparation branch nor an accepted host limitation establishes full V1 or compiler parity.

Perform one bounded closeout. Keep all changes in editors/. Use the current AGENTS.md routes, redundancy/performance and correctness checklists and the existing phase evidence ledger. Do not start another general refactor or change compiler, codec, root documentation, CI or main roadmap. The retained ABI 14 decision, scanner and conservative guest reuse have measured evidence. In particular, the incremental relexing regression is attributed to Tree-sitter's reuse rule rather than the scanner. Do not re-run failed ABI/scanner experiments without a changed upstream prerequisite. Retain the measured guest cache cost and SQL asset cost as known tradeoffs.

### C01 - Close ordinary reference highlighting gaps

**Observed capture gap.** `tree-sitter-moth/query-src/expression-highlights.scm` classifies calls, member names, choice forms and provider paths. `template-highlights.scm:2-8` gives a neutral variable capture only to a single, complete identifier interpolation. `moth-highlights.scm` covers declaration names and some contextual roles but not ordinary value reads. The actual shared expression grammar (`common/expressions.js:85-157`) uses identifier leaves for binary operands, grouped values, receivers and qualified selections. Thus a valid name in `[theme + 1]` or `[(theme)]` can have no Moth identifier capture while `[theme]` does. The previous Zed patch witness explicitly observed these gaps. A bare qualified value's selected identifier and ordinary source binding/return value references also lack a general authored role.

Use a neutral syntactic reference capture for proven code positions, not inferred mutability, type or symbol resolution. Add compact shared patterns for expression contexts and the necessary root-only value contexts. Consider a small existing CST distinction only if it genuinely simplifies the queries without destabilising the grammar. Do not apply a blanket identifier capture that colours recovered HTML tag names or overrides declaration, trait, type, parameter, field, constructor and call roles. Preserve the existing malformed-interpolation regression in `tests/captures.test.cjs`. Check actual capture precedence in all four hosts. This fixes ordinary highlighting, not the upstream Zed clipping algorithm; the latter remains accepted and external.

**Gate:** exact UTF-8 ranges for simple, grouped, arithmetic, member-receiver, qualified and argument expressions, and ordinary source reads, with corresponding declaration and malformed controls. Verify native/Wasm captures and installed editor rendering on the same mixed witness. Do not modify semantic meaning or add an LSP.

### C02 - Make generated query freshness an explicit packaging invariant

**Observed workflow gap.** `tree-sitter-moth/scripts/grammar.cjs:20-39` checks authored fragments against materialised queries when testing or regenerates them when generating. `scripts/build.cjs` builds and assembles the already-generated query files. `vscode/scripts/stage-assets.cjs:10-28` runs the Wasm builder and copies that output into dist; it does not run the grammar query freshness check. The native asset stamp likewise binds materialised query bytes, not the authored fragments. Consequently a change to query-src followed only by the VS Code build can package the old query even though its build and integrity checks pass. This is not evidence that the validated snapshot contained stale output.

Reuse the existing materialisation check at the packaging/build boundary where appropriate, including native installation if the same check is cheap. Do not implement another query manifest or run a full parser generation for every TypeScript-only edit. Retain the deliberate rule that generated C and node metadata are compiled inputs. Document the exact regenerate-before-build requirement for grammar source changes. A selected-commit Zed projection must check its own inputs, not dirty working-tree queries. Prefer a simple non-mutating drift check; if extending that check to Zed would introduce unnecessary ownership, rely on the selected committed snapshot and its qualification evidence.

**Gate:** mutate an authored highlight fragment in a scratch checkout without regenerating; the relevant full build must fail with the existing regeneration remedy, or explicitly require and enforce the existing generation step. Regenerate and demonstrate correct packaged query bytes. Keep the type-only Code build fast and unchanged. Preserve native stamps, deterministic source generation and installed package tests.

### C03 - Remove production paths that only support inspection tests

**Observed cleanup candidates.** `neovim/lua/moth/init.lua:191-229` defines a recursive `language_at` and exported `active_language`, which perform range inspection and a scoped parse. The inspected consumer is `neovim/tests/integration.lua`; the plugin's native highlighting/structure paths do not call it. `neovim/lua/moth/injections.lua` exports `is_markdown_marker` for this inspection path. `emacs/moth-ts-guests.el:456-462` exposes a private content-ranges wrapper that refreshes guests and converts the existing range vector to a list; its inspected caller is an ERT assertion. Search the entire current tree and documentation before removing either, including any supported public interface.

If they have no real production consumer, move only the necessary inspection into the owning tests or use native range APIs directly. Keep the actual native language-at-point function in Emacs and the shared production projection/range logic. The test must still check real installed host trees and paint; do not replace it with a duplicate implementation which merely restates an expected result. Deletion or relocation is enough. Do not add an inspection API framework.

A related small repeated-work cleanup: `emacs/moth-ts-font.el:150-162` invokes the generic-listing classifier for every listing body even though only an operand-less code directive can receive that face. The Neovim and Zed generic-listing queries already narrow to `code_directive !operand`. Narrow Emacs's query to the same structural candidate and keep the existing validity check if needed for recovered heads. Verify no changes to explicit, unknown, computed, generic or malformed listing colours. Reject this cleanup if it removes necessary recovery behaviour.

**Gate:** no lost native render/range or lifecycle assertions, no new runtime helper solely for tests, and a smaller production surface. Use the documented native and shared gates.

### C04 - Keep qualification failure handling bounded and reproducible

**Observed harness gap.** `vscode/scripts/test-host.cjs:17-34` sets a 60-second timeout, sends one termination signal, then waits for exit indefinitely if the owned process does not respond. The installed test already experienced a host which completed assertions but did not quit. The install invocation at line 83 is also synchronous without a timeout. The correct result receipt must remain mandatory.

Make the private automated host timeout actually bounded, using only the process it started and its private-profile lifecycle. Use a short bounded termination grace and force termination if necessary. Ensure timers and resources are cleaned up on all completion/error paths. Give the install command an explicit bounded failure too if applicable. Preserve useful failure logs, private-profile isolation and the manual launch's distinct lifetime. No process-wide kill, arbitrary increase of the timeout or acceptance of a receipt without host completion. A small controlled child-process witness can test the unresponsive case without launching an actual editor. Keep the solution local to the existing launcher.

The new Emacs GUI evidence was produced with a temporary script. Ensure the persistent README/qualification ledger describes a repeatable manual GUI check with exact fixture and assertions. Reuse the existing batch/terminal tests. Do not commit scratch logs, benchmark data, private profiles, temporary clones or build artifacts, and do not reconstruct deleted scratch files merely to preserve them. Zed's ordinary graphical install, editing and theme checks can still be done locally if the host is available. Record only actual observations and leave the accepted upstream clipping failure open as non-blocking.

### C05 - Resolve preparation status and stop

The latest `roadmap.md` status, M1/M3 exit wording, `zed/README.md` heading and the ledger's activation handoff still treat a released Zed clipping fix as a blocking condition. Update the current status and gate interpretation to reflect the lead's explicit decision. Preserve the historical measurements, R09 upstream witness and accepted TextMate restrictions. Record deferred platforms and hosts without implying that they passed. The external upstream patch/submission material is separate from this branch. Do not reconstruct or submit it here.

Distinguish preparation-complete, activation-ready, integrated merge-ready and release-qualified. The delivered syntax/codec differential checks, CSS compiler mode parity, named recovery witnesses, final compiler lexical alignment and M5 compiler tooling remain separate activation work. Snippets and more expressive context-aware editing remain unimplemented or conservative; retain them as later milestones rather than adding four speculative editor frameworks in closeout. A formal merge still needs the normal integrated repository gates and lead approval.

Run the applicable targeted gates after each C item, then the clean-checkout macOS shared/native/Code/Zed qualification from the existing ledger. Recheck exact bytes, regenerated files, PR scope and isolated host behavior. Record dispositions and actual commands/results in the ledger. Use independent review where available. If a finding is disproved, close it with evidence rather than adding unnecessary code. Do not reopen measured rejected approaches, defer new feature work and stop once the bounded improvements and current gate wording are verified.

---

## Historical resume review (R01-R10)

Review baseline: `5918cc7c87b0a68ae79cbb77e72e9ea14e4b5d4e` on `editor-support`, PR #57.

## Mandate

Continue editor-only work on this branch. The existing preparation is useful and should be retained. The next objective is to reduce unnecessary implementation complexity and improve measured editing costs while closing the remaining host blockers. Do not expand the language surface merely to make the preparation look complete.

Read [pre-activation-progress.md](pre-activation-progress.md), [pre-activation-plan.md](pre-activation-plan.md), [design.md](design.md), [highlighting.md](highlighting.md) and [roadmap.md](roadmap.md). Follow the repository's AGENTS.md reading routes, the style and testing guides and the redundancy/performance audit checklists. This handover supplements the qualification ledger, rather than replacing its evidence.

All tracked changes must stay inside `editors/`. Do not change compiler or codec code, the main roadmap, global audit records, CI or root manifests. No release, publication, merge, rebase onto the syntax branch or upstream repository changes without separate approval. Preserve the current syntax authority (`feb4779b83abfac2173f4e7b453bd47e2590f3d0` at the preparation checkpoint) and reconcile with the final delivered language later. Do not introduce compatibility syntax, a second production parser, a universal editor abstraction or compiler semantics into the grammar.

The project lead authorised the review and preparation of this handover, not changes to implementation in the review commit itself. The implementing agent should execute the bounded improvements below and investigate the explicitly identified hypotheses. Do not treat every investigation as an instruction to add code.

## Baseline and evidence

The previous agent reported passing native and Wasm gates with 284 corpus cases, 18 exact capture tests, scanner replay and guest runtime coverage, plus macOS checks for the four pinned editor hosts. See the qualification ledger for actual commands, versions, scope and exclusions. Reproduce the gates before changing their owners. Do not claim that this static review independently reran them.

The review inspected the shared lexical, expression, declaration, annotation and construction rules, the shared external scanner, the Wasm guest runtime and VS Code document/provider ownership, the native editor selection and rendering adapters, representative TextMate rules, packaging and installation scripts, test contracts and the qualification ledger. The findings are a targeted cross-owner source review, not exhaustive line-by-line coverage of every generated file, corpus case, host harness or the internal Markdown scanner. No independent reviewer or real editor/compiler toolchain was available to the reviewer. Performance benefits proposed below are unmeasured unless explicitly identified as existing measurements.

Use these dispositions:

- **Observed:** a concrete redundant operation, conflicting contract or maintenance problem is visible in the reviewed source. Verify its surrounding invariants before editing.
- **Measured lead:** previous measurements establish the cost, but not necessarily its cause.
- **Investigate:** a plausible simplification or performance opportunity requiring a focused experiment. Discard it if the evidence does not justify the change.
- **Existing blocker:** a failure already recorded by the qualification work. Resolve the existing witness rather than inventing a second tracking system.

Prioritise proven deletion and reuse. A consolidation does not need a benchmark win if it removes genuine duplication with the same behaviour. A new cache, scanner state, specialised fast path or more complex data structure needs stronger evidence. Keep the smallest solution that passes the intended contract.

## R01 - Consolidate native asset verification

**Observed. High confidence.** Small, useful cleanup before touching hot paths.

`neovim/scripts/install.cjs:13-39` and `emacs/scripts/install.cjs:19-39` independently establish platform suffixes, locate the library/query/notice/stamp, check the files, read the asset bytes, reject empty content and compare `nativeAssetStamp`. The stamp implementation is already shared. The surrounding verification and its failure conditions are not.

Merge the identical checked-reader responsibility with its existing shared asset owner (currently `tree-sitter-moth/scripts/build.cjs`). Keep each host's projection, filenames, query adaptation and installation layout local. Prefer a single small function returning verified assets over an installer framework or callbacks for every filesystem operation. Pass already verified bytes on to the projections. Do not hash one file and later copy potentially different bytes from the source path.

The existing buffering of the asset inventory before writing the installation is deliberate: invalid or stale assets must not leave a partial usable installation. Do not trade that contract for a small transient allocation saving. Preserve the existing destination and cleanup policy, notices, selected ABI and source-identity checks.

**Acceptance:** extend the existing native-install tests to exercise both consumers with missing, corrupt and stale assets and absent/empty notices as needed. Prove equivalent successful installation trees and failure cleanup. Delete the duplicate checks rather than leaving forwarding copies. Run both native installation and actual host gates. This is a maintenance improvement, not a claimed runtime speedup.

## R02 - Make projection provenance explicit and reuse query assembly

**Observed duplication and provenance ambiguity.** Inspect `tree-sitter-moth/scripts/build.cjs:189-202` and `zed/scripts/project.cjs:98-105`. Both assemble a primary query, its optional base and the optional extension in the same order. Native staging has a stronger snapshot requirement than a casual live-file read. Zed separately archives a selected source commit.

The Zed projector archives grammar and query sources at the requested revision (`project.cjs:135-138`), but executes the projector and imported build/query helper code from the invoking checkout (`project.cjs:6-7,105,156`). The qualification test which removes live query sources is useful, but does not establish that changes to the live projection scripts cannot change the result. Treat the projector implementation as an explicit reproducibility input. Prefer the simplest proven contract: require matching projector sources for a selected revision, execute the relevant committed tools or record the tool revision separately and describe the resulting identity accurately. Do not quietly claim that a grammar commit alone determines the extension if it does not.

Try sharing the small portable-query assembly operation before mapping captures to the host. Preserve byte order, licence provenance, committed-snapshot reads and staged native reads. If sharing would require a broad filesystem abstraction or obscure the staging contract, keep the local operations and add a direct equivalence check instead. The role mapping and actual native predicates are different responsibilities and must stay host-specific.

The Zed archive also names `common/scanner.h` directly, whereas native staging consults the grammar descriptor's external files. Check whether the same descriptor can own the dependencies for both without adding a parallel inventory. Preserve all required vendored notices and scanner sources.

**Acceptance:** reproduce a projection from a clean committed checkout and compare byte-for-byte output with a second projection. Change a live projector/query transformation while holding the selected grammar revision fixed: the selected provenance policy must reject the mismatch or identify the different tool input, rather than silently contradict its guarantee. Exercise the existing removed-live-query-source witness and the native stamp tests. Do not redesign the package format.

## R03 - Investigate source scanner complexity before further grammar expansion

**Measured lead, with concrete structural cleanup opportunities.** The qualification ledger records Moth incremental parsing increasing from 0.219 ms to 0.922 ms on the matched workload. A fresh parse of the edited document is 3.883 ms. The later grammar initiates lexical work on roughly 802-803 of 964 rows in the measured workload rather than one. These numbers establish a locality regression, not proof that the scanner alone caused it or that the original much smaller grammar is a reasonable target.

The shared external scanner (`tree-sitter-moth/common/scanner.h`) is now 811 handwritten lines. Review especially:

- `scan_statement_break` and `line_initial_continuation` (around lines 159-181 and 246-260), where lexical decisions look beyond statement boundaries.
- `next_line_starts_binding` and `scan_symbolic_operator` (263-327), where recovery can inspect the following declaration.
- `starts_configuration_target`, annotation boundaries and dependency continuation (192-235 and 439-481).
- The dispatch/trivia loop in `SCANNER(scan)` (699-811), including states where speculative scanning cannot produce a useful token.

First repeat the ledger's benchmark, then record scanner invocations and lookahead distance by token class, rows revisited and reuse/parse-state behaviour. Use representative valid files as well as an actively edited incomplete file. Include edits before and after a continuation, Unicode/CRLF, comments, dependency lists and annotations. Repeat at increasing file sizes and distinguish setup, incremental parse and fresh parse. Keep instrumentation and raw profiles local. Attribute the regression before selecting a change.

There is already scope for small deletion independent of that attribution. Several horizontal-space loops implement the same rule as `advance_horizontal_whitespace`; the explicit CR/LF consumption in `next_line_starts_binding` overlaps `advance_line_ending`. Inspect whether the trivia lookahead in `scan_trait_receiver_open` can reuse the existing comment/layout traversal in `scan_dependency_layout` with an appropriate local name. Only consolidate equivalent traversal and advancement semantics. Annotation blank-line restrictions, arm boundaries and unary/operator distinctions are not all identical trivia contracts. Do not create a general scanner framework.

The existing full Unicode lookahead and incremental replay tests address real invalidation failures. Removing lookahead just because it reads beyond the token is not a fix. Preserve exact native/Wasm fresh-versus-incremental CSTs and recovery around all existing witnesses. Seek a smaller grammar-owned rule or bounded lexical decision where possible. If correctness requires the current lookahead, retain it and document the evidence.

**Acceptance:** record per-cause measurements and a concrete disposition for the main regression. Compare the same valid/recovery inputs and native/Wasm results. Run the corpus, exact capture and scanner replay suites. Only claim a speedup with comparable measurements and no material loss of locality or correctness on other representative inputs.

## R04 - Test whether ABI 15 can remove reserved-name machinery

**Investigate. Potentially more valuable than scanner micro-optimisation.**

The first-party parsers still use ABI 14. `grammars/moth/declarations.js:5-27` constructs exclusion regexes because that ABI cannot express the reserved word sets needed here. The scanner's `scan_source_word` (71-102), the JavaScript lexical prefix rules and positional external token lists maintain overlapping facts and boundary handling. All four pinned hosts already load some ABI 15 guest parsers. That makes a first-party ABI 15 experiment worthwhile, not automatically safe.

Tree-sitter 0.25 introduced reserved-word sets. Consult the [0.25 release](https://github.com/tree-sitter/tree-sitter/releases/tag/v0.25.0) and [grammar DSL documentation](https://tree-sitter.github.io/tree-sitter/creating-parsers/2-the-grammar-dsl.html). Test the actual pinned generator and runtimes. A supported ABI number alone does not establish reserved-set or incremental behaviour parity.

In a disposable experiment on one root, test `reserved` contexts for exact language words and receiver-specific names. Keep separate the compiler/codec's case-insensitive reserved user-name policy and the editor's syntactic word recognition. Cover ordinary identifiers with a reserved prefix, Unicode, `case`, `into`, retired words, `this`/`This`, configuration types, dependency/annotation boundaries and raw bodies. Determine whether the regex exclusions and scanner word-table work can actually be deleted. Compare generated state count and C size, incremental/fresh trees and native/Wasm runtime results. Check the actual host loaders and captures before choosing a new ABI for production.

Whether or not ABI 15 succeeds, verify the positional agreement between the external token declarations in JavaScript and the C enum. A small drift assertion in existing tooling is preferable to a new code-generation system. Do not maintain both ABI14/15 grammar implementations. If the spike buys no meaningful simplification or has unresolved runtime constraints, discard it.

**Acceptance:** a measured comparison and a keep-or-replace decision with named deletions. A successful migration must replace the old mechanism and regenerate once, with the full pinned host suite green. Do not opportunistically upgrade unrelated guests or toolchains.

## R05 - Eliminate unnecessary work on unchanged guest bodies

**Observed repeated work; optimisation benefit must be measured.**

`tree-sitter-moth/runtime/guests.cjs:124-173` walks named nodes to discover guest bodies, including ordinary source without templates. On a new snapshot, `GuestSession.update` (298-358) loops over selected units, edits the old tree where eligible, calls parse for each unit and captures each guest's query again. `appendMarkdownInline` (270-284) also parses each Standard Markdown inline region. The previous entries survive until final cleanup. The returned parser tree is reused incrementally where possible, but that is not the same as avoiding work for an unchanged sibling.

`vscode/src/documents.ts:160-209` already caches tokens within one snapshot, and `refresh` deliberately parses only the root at edit time. Preserve the lazy loading and bounded edit replay that the final qualification fixes introduced. Do not reintroduce eager guest work. Multi-range batches and skipped versions intentionally take a conservative rebuild path.

Use the existing runtime-test parse counters and extend them to distinguish discovery, actual parse invocations, capture queries, inline parses and retained trees. Measure 1/16/64/256-body files, a plain Moth source file with no guest, repeated identical requests and edits inside one body, in its interpolation, before its range, in its formatter and in unrelated source. Include shifted bodies, CRLF, astral characters, nested Markdown and failed queries.

Two experiments, in order:

1. Compare targeted body discovery using the actual root grammar's query API against the general named-node traversal. Include malformed roots and nested notes/listings/head operands, whose traversal exclusions are important. Prefer the direct and faster equivalent path.
2. If profiling shows useful savings, avoid re-parsing and re-querying a guest whose authored text, identity and range projection provably did not change. Start with unaffected same-position siblings. Shifted captures and edits to typed Markdown marker ranges need more care. Do not retain old root Nodes or absolute ranges as though they belonged to the new snapshot.

Use the smallest correct reuse policy. Reuse existing `GuestSession` ownership, not a new cache service. Avoid per-body copies of the entire source and retain exactly the current trees. If precise invalidation costs more or introduces fragile bookkeeping, retain the existing parser reuse instead.

**Acceptance:** fresh versus incremental capture equality for the same mixed files, fewer actual unnecessary operations on the targeted workload, no leaked or double-deleted trees and correct failure atomicity. Keep the existing parse-reuse, cancellation, missing-guest and failed-query tests meaningful. Do not modify an assertion merely to permit a less correct implementation.

## R06 - Remove unnecessary retention in the VS Code document cache

**Observed.** `vscode/src/documents.ts:35-45,188-209` retains both the guest capture array and the composed semantic tokens after publication. `refresh` around line 281 also uses the presence of captures as a guest-readiness sentinel. Guest captures can carry body node references even though the VS Code consumer only needs ranges and roles.

After a successful token publication, the flattened guest captures need not normally survive alongside the final tokens. Use the existing completed-snapshot/token ownership to establish transfer readiness and release redundant intermediates. Preserve any state required for retry when cancellation occurs before publication. Keep the same-version cached token fast path, explicit missing/empty guest cases and current session transfer behaviour.

Review whether any other retained temporary is only used while composing tokens. Do not add another state hierarchy to remove one field. Root snapshots, line indexes and edit verification have actual structural and correctness uses. Do not replace the existing edit validation or overlap resolution with a speculative faster version.

**Acceptance:** test completed and cancelled requests, concurrent requests, stale versions, empty/missing guest results, one edit, batches, close and disposal. Check that no retained capture references are needed by the next snapshot. Record retention changes separately from timing claims.

## R07 - Bound native adapter recovery and keep host policies aligned

**Observed repeated failure work; cross-host duplication needs restraint.**

In Emacs, `moth-ts--create-parser` in `emacs/moth-ts-assets.el:81-120` caches successfully loaded settings but failure only deduplicates the warning. `moth-ts--load-settings` can repeat filesystem/registry/ABI/query work for each unavailable guest. `moth-ts--collect-guests` and the guest refresh in `moth-ts-guests.el:403-448` revisit bodies on edited ticks. An unavailable asset has no retained parser entry, so many bodies can repeat the same unsuccessful load attempt.

Resolve failure once for the appropriate lifetime (at least the current refresh), with an explicit recovery boundary consistent with the documented reinstall/restart behaviour and any changed asset directory. Test many bodies requesting one missing language and healthy siblings. Do not introduce a permanent global failure flag that would defeat an existing supported recovery path.

The native Emacs adapter also manages body-local parsers, overlays and on-demand Font Lock. The Neovim and Emacs adapters cannot simply share the JavaScript implementation. Measure whole-root selection, overlay/range synchronisation and visible-region queries on large MTF documents before adding native caches or special cases. Preserve narrowing, user options, host-native clipping and parser cleanup. Neovim already has per-host query injection ownership and Emacs needs its own range mapping. These are deliberate boundaries.

There is genuine repeated formatter policy in `runtime/guests.cjs:21-173`, `neovim/lua/moth/injections.lua:12-123` and `emacs/moth-ts-guests.el:29-176`: eligible heads, grouped documentation operands, expression markers versus opaque children and exact source intervals. Keep one behavioural contract and reuse fixtures across these owners. Avoid translating all adapters through a new universal parser/protocol. Prefer consolidating static facts into existing grammar/query assets and registry where practical.

Test the recursive head-only/grouped marker walks in JS and Lua with deep valid and malformed nesting. Emacs already uses an iterative walk. Check malformed root recovery as well as well-formed MTF. Change the walk only if needed to prevent unbounded stack use or reduce measured work. The Zed projection has its own host limitations (see R09).

Review wording and actual captures for implicit MTF Markdown with explicit non-formatter directives. The existing policy deliberately treats `$supplied` specially and suppresses defaults for other explicit directives. Align the editor contract with the recorded approved behaviour and pinned template-scope reference. Do not introduce a new semantic decision for the compiler. Include actual permitted `$fresh` and other structural directive examples, explicit overrides and nested children. Keep the already recorded `$css` compiler-mode parity item open.

**Acceptance:** repeatable missing-asset checks and cross-host fixtures for the same authored spans, including nested and recovery cases. Resolve policy discrepancies with the lead rather than silently choosing one host as canonical.

## R08 - Correct VS Code's remaining TextMate issues while reducing rule duplication

**Existing release blockers, plus an observed maintenance opportunity.**

Retain the current split: Tree-sitter provides rich syntax and structure, while TextMate supplies native editing language scopes and semantic-off fallback. Wasm tokens do not repair native TextMate scope leakage.

Use the existing qualification witnesses:

- Inline CSS ending in `[$css "inline": color: red]`.
- HTML ending in `[$html:<div data-v="[name]"]`.
- A multiline `$code "markdown"` listing whose final paragraph ends in `x]`.
- Adjacent Moth interpolation in `<div[attrs]>`.

In the first three, the next line `healthy = true` must return to Moth editing scope. In the last, the native guest token must not swallow the Moth expression. Inspect the actual tokenizer stack and installed host scopes. Relevant rules are `template-body-css-inline`, `template-body-html`, `template-body-code-markdown` and their nested guest includes in `vscode/syntaxes/moth.tmLanguage.json`. A child grammar may retain a scope past the parent delimiter. Prove the actual cause before adding another begin/end pattern. Test incomplete input as well as the repaired valid form, actual Markdown/HTML/CSS guest styling and native editing operations with semantic tokens both on and off.

The MTF grammar now reuses the Moth grammar and the original agent already reduced the matching rules from 291 to 215. Do not undo that work. Remaining duplication includes direct `template-code-*` patterns and the per-language entries in `template-formatter-fallbacks`. Both encode aliases which also appear in the shared registry. Check whether the direct fast paths are still necessary after the boundary repair. Use real tokenisation and timings before removing them. Verify wrappers, nested head operands, incomplete heads, multiline listings and computed/unknown operands. Keep distinct patterns only when their precedence or scoping is required. Add a focused alias/embeddedLanguages drift check rather than a generic TextMate grammar generator.

For semantic-off TOML, verify the chosen Code version's available grammar. The pinned stock installation has none. If still absent, use a pinned, suitably licensed existing TOML TextMate grammar and declare/package its scope. Do not write a TOML parser or require an unpinned extension download. Prove actual key/value scopes, not just a `source.toml` scope name. Also verify the explicit `txt`/`text` plain presentation separately from operand-less generic code presentation.

**Acceptance:** close the exact four scope witnesses and the TOML case using both tokenizer tests and the actual host gate. Preserve native editing scope, theme control, literal bracket balance and existing fallback coverage. If a stock guest grammar cannot be bounded reliably through supported mechanisms, report the minimal counterexample and alternative to the lead. Do not force semantic highlighting on or silently degrade required fallback support.

## R09 - Establish a viable Zed clipping fix

**Existing blocker. Highest external architectural risk. Start the investigation early.**

The stock-host ledger records a guest HTML attribute capture of columns [49,63) across an excluded Moth interpolation [53,60) on row 1. The parser ranges are correctly grouped. The current renderer can still paint the entire guest node. See the pinned upstream `syntax_map.rs:101-115` and `buffer.rs:4269-4297` referenced in the ledger. Do not confuse correct injection selection with correct paint.

Check the current suitable stock Zed build and reproduce the problem with a minimal HTML guest and disjoint included ranges, outside the full Moth grammar if possible. Inspect the real renderer or a reproducible host paint observation. Determine whether an upstream fix exists. If not, establish the narrow upstream correction: intersect each guest capture with its allowed authored intervals, preserving both valid fragments and the Moth hole. Prepare an issue/patch proposal with minimal regression evidence if needed. No upstream submission or fork without approval.

Also investigate the bounded grouping limitations, invalid descendant head errors, malformed child truncation and Standard Markdown continuation prefixes listed in the ledger. The pinned query engine has a 64-match-state limit. Do not address arbitrary group depth by adding ever more enumerated query patterns. Prefer an existing host capability or a small grammar-owned structural fact that benefits every adapter without distorting the CST. Do not globally combine injections, discard the whole valid guest string, alter source bytes or substitute an LSP.

**Acceptance:** prove correct clipping of the real colours and exact authored ranges with the current supported host, including both sides of a split string and the interpolation. Complete the graphical install, theme and command checks. Record any external blocker with upstream revision, minimal reproduction and a concrete decision request. Keep Zed's V1 gate open until it actually works.

## R10 - Small build and coverage improvements

**Observed / investigate.** These are bounded follow-ups, not a new infrastructure project.

- `vscode/scripts/stage-assets.cjs:10-28` and the package build scripts rebuild and stage the Wasm inventory for an ordinary extension build. That is appropriate for a fresh package. For adapter-only development, document the existing TypeScript-only command (`npx --no-install tsc -p tsconfig.json`, after a valid asset build) if it suffices. Keep qualification/package builds fresh. Do not add a build cache or change asset provenance just to accelerate an edit to adapter code.
- The grammar package declares Node >=22 while the Moth Markdown grammar requires Unicode 17 tables. The documented qualification uses Node 24.21.0. Make the declared toolchain floor and prerequisite message consistent with the actually supported runtime. Keep lockfiles, npm install approval and deterministic generation. Do not broaden the support claim simply because a later Node version satisfies a numeric range.
- Inspect the small identical parameter/field declaration shapes in `grammars/moth/declarations.js:79-95` in the grammar cleanup. If the contracts really coincide, share a local rule factory while retaining the public node names. Do not merge distinct member/type semantics for a few lines of savings.
- `neovim/scripts/queries.cjs:25-38` and `zed/scripts/queries.cjs:39-42` both identify capture tokens while avoiding quoted strings and comments. If query assembly cleanup exposes an exact common operation, share only that operation and test escaped strings, CRLF, comments and literal at-signs. Keep the actual role translations and predicates local.
- SQL accounts for about 13 MB of the approximately 20 MB uncompressed guest Wasm inventory in the recorded qualification. The VSIX is much smaller and guests load lazily. Measure first load and retained runtime memory by language before proposing size reductions. Do not remove a required guest, change pinned parser versions or add eviction merely because the generated artifact is large.
- Fill the missing exact authored-range witnesses listed in `highlighting.md`: keyword families, special punctuation/arm colon, `none`, type definition and type parameter roles, method roles, the `into` label and `$escape_html`. Reuse the existing capture tests and mixed fixtures. Do not invent a doc-comment token or give ambiguous identifiers semantic roles. Keep compiler-side deferred closure/channel forms out of this slice.
- Check test ownership as changes land. The old single-chunk injection negative fixture proves why the replacement exists. Native/Wasm parity and actual host paint are distinct tests, not redundant merely because they use the same source. Keep malformed-input and replay witnesses when pruning. The generated C is not handwritten bloat.

## Resume sequence

Work in stable commits, with independent tasks parallelised only when their shared owners are settled.

1. **Resume and baseline.** Fetch the actual branch tip, confirm the reviewed revision or inspect intervening commits, reproduce the recorded qualification baseline. Check existing fixes before repeating a finding. Establish the matched performance baseline and the affected source counts.
2. **Small consolidation slice.** Execute R01 and the proven parts of R02/R06/R07/R10 with focused tests. Keep each owner and lifecycle clear. Review the diff for real deletion, unnecessary helpers and scope.
3. **Host blocker investigation.** Begin R08 and R09 early, independently of scanner optimisation. Close local scope issues and establish a feasible Zed correction or an explicit external blocker. Report design choices requiring approval before expanding the architecture.
4. **Grammar efficiency slice.** Investigate R03/R04 together so the ABI decision can remove scanner responsibilities before local optimisation. Benchmark on the full settled grammar and maintain all recovery and parity tests. Carry only measured or demonstrably simpler changes into production.
5. **Runtime efficiency and conformance slice.** Investigate R05 and remaining R07/R10 items. Reuse the existing test counters, expand exact witnesses and prefer removing repeated work to introducing new state. Validate all consumers affected by shared query or range changes.
6. **Qualification.** Re-run the full recorded native/Wasm and actual editor gates, then broaden platform coverage using the existing isolated harnesses. Test available Linux and Windows hosts and appropriate current editor versions. Record explicitly which GUI, remote or browser hosts have actually run. Do not assume support from a successful build.

At every stable checkpoint:

- Record revision, changed ownership, actual commands, results and limitations in the existing `pre-activation-progress.md`. Keep a concise disposition for each applicable R item: fixed, verified already resolved, rejected with evidence, measured investigation pending or blocked externally.
- Run the applicable shared validation, regeneration, scanner/capture/runtime checks, actual host tests and packaging/installation tests from the ledger. Compare generated output and check that no tracked path outside `editors/` changed. Do not commit generated binaries or scratch profiles.
- Obtain independent review of correctness, redundancy, performance attribution, test quality, style, comments, recovery and documentation wherever a subagent is available. Verify corrections, then close confirmed in-scope findings. Document review limitations rather than inventing a passing audit.
- Report handwritten code and generated artifact size separately. Inspect displaced paths and unused tests/helpers. Remove dead paths in the same change. Keep changes with no justified benefit out of the branch.

## Activation remains separate

The current preparation is useful, but it does not establish release readiness. Maintain the compiler/codec differential gate and the exact malformed-source and line-boundary witnesses already in the ledger. Reconcile the lexical inventory, directive modes and final syntax when the migration lands. Do not claim that editor parsing proves compiler acceptance. Do not add `moth check . --mon`, diagnostic transport, semantic LSP, release mapping or speculative future language grammar during this cleanup. Those remain separate approved work. Keep the PR draft and ask for the project lead's activation decision when the remaining gates have real evidence.
