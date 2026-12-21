# AUD-0232: Syntax qualification — Performance

- State: `closed`
- Kind: `Performance`
- Area: `contract.syntax_qualification` - Phase 14 deferred numeric receivers and catch validation, template diagnostics and Markdown, generic capture, projected allocation and borrow facts, editor grammar, consumer rebuilds and closure evidence.
- Coverage: `complete`
- Reviewed: `2026-12`
- Baseline: `93cfe2c5f8` against `ca5acd5799`. `just validate` passed 10,393 Rust and 4,460 project outcomes plus docs. 775 focused tests, 66 outcomes per profile and 12 watcher generations per profile passed. `just clippy-features`, `just boracle` (513), `just test-honesty-audit` (339 advisory, zero hard or integrity findings), `just ci-gate-docs` and editor `npm run validate` with deterministic regeneration passed.

## What was inspected

AUD-0232 · Performance · `contract.syntax_qualification` · `ca5acd5799..93cfe2c5f8`. Inspected changed numeric retention, failure classification and replay; template TIR formatting, Markdown and donor diagnostics; generic selection, freeze and materialisation; imported constant projection; borrow address facts and overlap; editor scanner and grammar; consumer tests and qualification evidence. Applied AGENTS, code-review skill, audit guide, Performance checklist, style and validation authorities, compiler/build/storage and borrow contracts, numeric, catch, collection, generic, visibility, constant and template references, both active plans and the activation and qualification ledgers. Checked existing findings and bug queue.

## Authorities read

Root rules, audit guide, Performance checklist, recording schema and style guide. Applied the qualification contracts for syntax and Custom Types, the integrated corpus ledger and relevant numeric, catch, template, generic, identity and borrow references. Generated parser C and separately sequenced work excluded.

## Existing findings and active plans checked

Checked prior coverage, open findings and the bug queue against the active coordinated syntax and Custom Types handoff.

## Findings

### AUD-0232-F01: Stop replaying growing Markdown prefixes for inline slots

- State: `closed`
- Kind: `Performance`

**P2 · Confidence 0.99 · Structural efficiency, unmeasured.** `src/compiler_frontend/ast/templates/styles/markdown/mod.rs:79–88,102–111`. `inline_slot_anchors` renders `lines[start..=end]` on each slot-bearing line. A captured inline slot followed by any `@` leaves `start` unchanged, even for a complete same-line link. Repeat the line `` `a[from label]b` @./guide (Guide) `` inside one `$md` wrapper with a supplied `label`. Each line captures its slot, but successive classifications revisit 1, 2, …, N lines. `blocks.rs:render_inline_blocks` and `parsing.rs:146–169` rebuild and copy the paragraph atoms on every visit. Discarding output does not eliminate these traversals.

**Counterargument:** Multiline link recognition legitimately needs preceding context, as the existing Markdown tests demonstrate. A completed link does not require retaining every preceding line. The canonical link separator permits one line break, and opaque slots cannot be crossed. Evidence of a bounded prefix or retained incremental parser state would disprove the finding; neither is present.

**Remedy and validation:** Bound classification to unresolved inline/block context rather than replaying completed prefixes. Preserve link-label continuation, headings, lists, structural barriers, opaque anchors and final authored diagnostics. Extend the existing Markdown controls with repeated complete links and the multiline near miss; compare classification work at increasing line counts under fixed settings.

### AUD-0232-F02: Resolve const call targets once during generic capture

- State: `closed`
- Kind: `Performance`

**P2 · Confidence 0.99 · Structural efficiency, unmeasured.** `src/compiler_frontend/ast/generic_functions/materialisation/preparation_freeze.rs:1120–1129,1135–1144`. `freeze_template` scans source names, namespace members and qualified references separately for each selected nonreceiver const function. `semantic_closure.rs:940–976` and `visibility.rs:172–189` select every source member of a referenced namespace. Extend `qualified_const_call_captures_only_its_resolved_helper` with N private const helpers in `helpers.moth`, retaining only `util.read_value(6)` in the generic. Each of the N−1 uncalled helpers requires a full unsuccessful scan of the namespace's N members. This work occurs before the imported-function exclusion and despite retaining just one executable row.

**Counterargument:** Selection must distinguish aliases, same-spelled helpers, constructor labels and qualified calls. Those distinctions justify resolving authored calls, not reverse-searching every visibility table per candidate. The existing selection and qualified-reference passes already encounter the necessary target identities. This differs from the queued body-local record-label overcapture.

**Remedy and validation:** Collect resolved called paths during the existing visibility and qualified-reference selection, then test path membership while freezing rows. Keep receiver candidate semantics, provider ownership, deterministic row ordering and private callable reachability unchanged. Verify free, qualified, namespace, label-only and imported generic controls; compare increasing namespace widths with one called helper and confirm the same captured row and rendered output.

## Checked and clean

Flat literals retain their direct path. Forward producers carry failure summaries rather than reconstructing registered operands. Replayed templates reuse completed expression IDs. Imported aliases and generated constant bindings reuse their respective folded values; donor diagnostic sites are excluded from semantic equality. Projected-only evidence is propagated through joins and invalidated on unknown routes; overlap still checks traversal and graph interactions. Editor binding variants share grammar generation. The ledger distinguishes emitted support growth, existing borrow-convergence costs and live rebuilds from warm-cache reuse. No new attribution of those measured costs to this patch is warranted. **Verdict: findings**, complete structural review of changed handoffs; no builds, profiling or measurements performed. Generated C, untouched systems and separately sequenced work excluded.

## Limitations

Static inspection of changed handoffs using the baseline checks above. No independent build, measurement or claims about excluded areas.

## Resolution and verification

Accepted after triage and corrected at `eba1b30d72`. Markdown classifies growing windows geometrically and restarts at a structural boundary. Resolved local call paths are selected during visibility and qualified-reference capture, not reverse-searched per const row. With four Rayon threads, interleaving the baseline and corrected debug CLI for one warmup and five measured `check --terse` runs, Markdown rows with a code slot and a complete link at widths 32/64/128 took median 23.22/25.45/32.38 ms before and 23.10/24.09/25.76 ms after. At the same widths a namespace with one called helper took 28.32/31.95/40.60 ms before and 28.52/32.05/40.36 ms after. No end-to-end namespace speedup claimed.

Independent correction review plus 334 affected Rust tests, 66 project outcomes and 12 watcher generations per profile, `just clippy`, `just source-audit` (zero findings) and `just ci-gate-docs` passed.
