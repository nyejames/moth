# Completed Audits Log

Historical formal audit resolutions and the index of reports with no outstanding findings. Preserve each decision and its verification record here, rather than in the open-findings queue. New Correctness audits use [bug reports](../bug-reports.md) and [coverage](./audit-log.md) without a formal closeout. The audit log independently records what was inspected and when.

- [Audit guide](./audit-guide.md)
- [Open findings](./open-audit-findings.md)
- [Closed reports](./audits/closed_audits/)

## Closed reports

- [AUD-0248 Source syntax — Diagnostics](./audits/closed_audits/AUD-0248-source-syntax-diagnostics.md). F01–F07 closed. Loop advice, error slots, late `case`, numeric and character boundaries, directive markers and binding suffixes were reproduced and independently verified. [Resolution and checks](./audits/closed_audits/AUD-0248-source-syntax-diagnostics.md#resolution-and-independent-verification).

- [AUD-0114 Integration-case selection and list/run consistency — Tests](./audits/closed_audits/AUD-0114-test-harness-selection-tests.md). `F01`–`F04` covered exact matching, combined tags, filtered execution and ordering. Closed `F05` on `feature/post-structural-hardening` with an ID-specific manifest rejection for distinct paths. Verified 17 manifest tests, 364 runner tests and unchanged list and run output on the shared fixtures.

- [AUD-0238 Integration test runner inventory-report projection — Redundancy](./audits/closed_audits/AUD-0238-harness-inventory-projection-redundancy.md). Branch `fix/aud-0238-harness-inventory-redundancy` (from `0547b49d0475651a2939d3a6981a0bb1d1ad57a8`). Closed `F01`-`F03`: `WarningMode` (lowercase `Serialize`) and `WarningExpectation::mode` replace `warning_mode_label`, summary label-vector scans, and duplicated success/failure warning-label branches (preserving schema-10 element order); `RenderedOutputExpectation::is_present` delegates to `self.assertion_count() > 0`; `GoldenMode` owns lowercase `Serialize` and `as_str`, deleting both private `golden_mode_label` helpers. Verified independently (`PASS`), `cargo test -p moth --lib integration_test_runner` (362/362 passed), and `cargo clippy -p moth --lib --tests -- -D warnings` (passed). Validated with full serial `just validate-full` before landing on `main`.

- [AUD-0240 Constrained closures — Diagnostics](./audits/closed_audits/AUD-0240-constrained-closures-diagnostics.md). `dec929355`. Callback guarantees name the parameter and the constraint to declare. Suspension messages state the closure rule. A bare callback, a forwarded guarantee and an unnamed input each report their own cause.
- [AUD-0241 Constrained closures — Performance](./audits/closed_audits/AUD-0241-constrained-closures-performance.md). `dec929355`. An allocation table flag records whether a closure lends captures. The export, merge and retention paths compute their sets once and skip inputs that cannot matter.
- [AUD-0242 Constrained closures — Redundancy](./audits/closed_audits/AUD-0242-constrained-closures-redundancy.md). `dec929355`. Trait roots store the resolved requirement, retained parameters have one owner and the callback tests use the shared classifier.
- [AUD-0243 Constrained closures — Tests](./audits/closed_audits/AUD-0243-constrained-closures-tests.md). `dec929355`. New cases cover waiting, fast arithmetic, missing guarantees, exported failures, generic receivers, Never bodies and control flow. The named rejections assert their reason.
- [AUD-0244 Constrained closures — Style](./audits/closed_audits/AUD-0244-constrained-closures-style.md). `dec929355`. Closure formation has its own module, invariant failures are reported and the misleading names are gone.
- [AUD-0245 Constrained closures — Comments](./audits/closed_audits/AUD-0245-constrained-closures-comments.md). `dec929355`. The comments state the current contracts and their reasons. A pending summary is an internal error.
- [AUD-0246 Constrained closures — Documentation](./audits/closed_audits/AUD-0246-constrained-closures-documentation.md). `dec929355`. Status text matches the delivered support. The memory plan owns the remaining acceptance rows and the overview owns the contract design.

- [AUD-0231 Syntax qualification — Diagnostics](./audits/closed_audits/AUD-0231-syntax-qualification-diagnostics.md). `eba1b30d72`. Fixed collection receivers distinguish nonempty immutable initializers from empty mutable bindings and field defaults. Growable and fixed controls check the literal opener.
- [AUD-0232 Syntax qualification — Performance](./audits/closed_audits/AUD-0232-syntax-qualification-performance.md). `eba1b30d72`. Markdown classifies growing windows geometrically and restarts at a structural boundary. Resolved local call paths are selected during visibility and qualified-reference capture, not reverse-searched per const row. With four Rayon threads, interleaving the baseline and corrected debug CLI for one warmup and five measured `check --terse` runs, Markdown rows with a code slot and a complete link at widths 32/64/128 took median 23.22/25.45/32.38 ms before and 23.10/24.09/25.76 ms after. At the same widths a namespace with one called helper took 28.32/31.95/40.60 ms before and 28.52/32.05/40.36 ms after. No end-to-end namespace speedup claimed.
- [AUD-0233 Syntax qualification — Redundancy](./audits/closed_audits/AUD-0233-syntax-qualification-redundancy.md). `eba1b30d72`. Const freezing consumes selected paths, without constructing discarded call sets for ordinary bodies. Imported constants cache only type and folded identity per origin; all local paths use one binding and registration sequence.
- [AUD-0234 Syntax qualification — Tests](./audits/closed_audits/AUD-0234-syntax-qualification-tests.md). `eba1b30d72`. The enclosing catch tests read a custom field from both retained map positions and assert key-before-value labels for incompatible producers.
- [AUD-0235 Syntax qualification — Style](./audits/closed_audits/AUD-0235-syntax-qualification-style.md). `eba1b30d72`. Classification carries FormatterAnchorId to the checked TIR lookup; nested list instances are matched by ID, not traversal order.
- [AUD-0236 Syntax qualification — Comments](./audits/closed_audits/AUD-0236-syntax-qualification-comments.md). `eba1b30d72`. The catch owner distinguishes producer evaluation order, success shape and enclosing exits. The formatter contract names the unchanged input IDs and the TIR lookup explains their absolute child positions.
- [AUD-0237 Syntax qualification — Documentation](./audits/closed_audits/AUD-0237-syntax-qualification-documentation.md). `eba1b30d72`. The ledger distinguishes three dual-site default diagnostics from the application-only wrong-receiver refusal.

- [AUD-0227 Syntax corpus — Tests](./audits/closed_audits/AUD-0227-syntax-corpus-tests.md). `6d8a7123bf`. Quoted list and map braces survive source and codec comparisons and exact writer round trips. Unquoted braces still fail at the opener.
- [AUD-0230 Syntax corpus — Documentation](./audits/closed_audits/AUD-0230-syntax-corpus-documentation.md). `6d8a7123bf`. The ledger distinguishes an empty Bool conditional from non-exhaustive selection and preserves the folded-graph guard effect order.

- [AUD-0224 Syntax corpus — Diagnostics](./audits/closed_audits/AUD-0224-syntax-corpus-diagnostics.md). No findings at `0424424527`. Retired control, region, collection and map forms retain distinct errors at authored tokens. Missing trait assignment reaches callable naming rather than trait parsing. Empty-body rejection preserves the colon and entry-specific repair; capacity-only syntax, proven overflow and unknown bounds remain separate reasons. MON preserves its independent error code, field path and opener span. Freed identifiers and quoted structural words reach typed source and codec comparisons. Both expanded runtime fixtures retain warning prohibition and exact output on both targets. The ledger distinguishes deferred features, target refusals and intentional trailing-comma acceptance. No production diagnostic machinery changed. Coverage complete for changed handoffs; static review using supplied validation evidence, without rerunning builds or independently reproducing CLI output. **Clean — no findings.**
- [AUD-0225 Syntax corpus — Performance](./audits/closed_audits/AUD-0225-syntax-corpus-performance.md). No findings at `0424424527`. Complete for changed handoffs. The root benchmark preserves one runtime render and the single-file CLI check. Root and documentation edits participate in workload fingerprinting. Expanded parity and receiver cases use existing test pipelines; both runtime scenarios extend existing backend executions rather than adding harness launches. No production compiler passes, caches, instrumentation or retained representations changed. No consequential structural performance finding. Prior 152-case preflight establishes benchmark validity, not timing equivalence. No builds or measurements run; cumulative performance qualification remains Phase 14. **Clean.**
- [AUD-0226 Syntax corpus — Redundancy](./audits/closed_audits/AUD-0226-syntax-corpus-redundancy.md). No findings at `0424424527`. No consequential redundancy findings. Source and MON rejection tests exercise independent grammar owners; parity fixtures compare typed results rather than duplicating either parser. Empty-body receiver cases protect distinct contexts and exact sites. Repeated-slot unknown capacity differs from direct deferred-width and proven overflow cases. Existing primary integration scenarios absorb the migrated sibling-selection and empty-text equality controls without additional registrations; identical backend expectations remain independently enforced. The ledger records comparison evidence without replacing manifest ownership. No compatibility path, duplicate grammar, permanent migration scaffold or competing operational inventory was introduced. Declaration-local `type` remains intentionally executable. Read-only review; supplied validation evidence was not rerun. Unchanged compiler internals and Phase 14 qualification excluded.
- [AUD-0228 Syntax corpus — Style](./audits/closed_audits/AUD-0228-syntax-corpus-style.md). No findings at `0424424527`. Complete for changed handoffs. Retirement tests retain explicit source shapes, diagnostic boundaries and valid neighbours. Capacity and empty-receiver cases use existing subsystem owners. MON fixtures distinguish schema, source and decoded values without adding another abstraction. Template and Unicode scenarios preserve readable runtime boundaries and explicit dual-backend expectations. The benchmark, progress updates and ledger distinguish executable syntax from deferred capabilities. No consequential Style findings. Read-only review; relied on supplied validation evidence without rerunning gates. No independent full-corpus qualification or review of unchanged compiler internals.
- [AUD-0229 Syntax corpus — Comments](./audits/closed_audits/AUD-0229-syntax-corpus-comments.md). No findings at `0424424527`. The repeated-slot comment accurately distinguishes the receiver’s total emitted bound from the deferred fill. The sibling-markup comment agrees with both guard outcomes and exact HTML and HTML-Wasm expectations. Retirement, empty-receiver and capacity-only cases communicate their intent through named tests, diagnostic reasons and authored spans. MON fixtures retain the distinction between legal identifiers and quoted data through typed comparisons. The benchmark root retains its placement explanation and explicit runtime fragment. No consequential misleading, missing or noisy comments were introduced. Existing unrelated comment debt and public documentation quality are outside this review. Prior validation evidence was supplied; no builds, tests or edits performed.

- [AUD-0217 Naming and regions — Diagnostics](./audits/closed_audits/AUD-0217-names-regions-diagnostics.md). `c40c09102e`. JS naming failures retain the Moth import site. Placement guidance distinguishes region statements and runtime entry fragments from declaration modifiers.
- [AUD-0218 Naming and regions — Performance](./audits/closed_audits/AUD-0218-names-regions-performance.md). `c40c09102e`. Entry headers retain and move typed runs rather than recapturing their operands. Static comparison: 3 runtime runs on speed-test and 96 three-modifier runs on the stacked input eliminate 3 and 288 repeated captures respectively; they retain that many prepared annotations until consumption, plus one range per run. Three debug CLI checks per input gave median peak RSS 487,997,440 → 488,161,280 and 36,700,160 → 36,732,928 bytes respectively. Process RSS is not an isolated allocation metric. No speed claim.
- [AUD-0219 Naming and regions — Redundancy](./audits/closed_audits/AUD-0219-names-regions-redundancy.md). `c40c09102e`. The entry cursor consumes prepared annotations. Preparation no longer transports a never-produced warning bag; AST warnings move directly to their consumers.
- [AUD-0220 Naming and regions — Tests](./audits/closed_audits/AUD-0220-names-regions-tests.md). `c40c09102e`. Root declaration targets and both authored placement spellings now exercise their intended rejection sites.
- [AUD-0221 Naming and regions — Style](./audits/closed_audits/AUD-0221-names-regions-style.md). `c40c09102e`. The bracket owner validates the runtime marker and eligible companions together before recording the entry range.
- [AUD-0222 Naming and regions — Comments](./audits/closed_audits/AUD-0222-names-regions-comments.md). `c40c09102e`. Dispatch now explains immediate fragment emission, ordinary re-entry and the corresponding constraint boundary.
- [AUD-0223 Naming and regions — Documentation](./audits/closed_audits/AUD-0223-names-regions-documentation.md). `c40c09102e`. The support matrix and generated progress page describe preceding-line `$runtime` instead of the removed tilde prefix.

- [AUD-0210 MON cutover — Diagnostics](./audits/closed_audits/AUD-0210-mon-cutover-diagnostics.md). `ad85886e67`. Named receivers report the expected name. Anonymous receivers explain that the qualifier must be omitted. The same distinction survives default validation.
- [AUD-0211 MON cutover — Performance](./audits/closed_audits/AUD-0211-mon-cutover-performance.md). `ad85886e67`. Move the charged variant name into the completion path and recover it for the result. The long-name case completes both omitted groups within 600 decoded bytes. No timing claim.
- [AUD-0212 MON cutover — Redundancy](./audits/closed_audits/AUD-0212-mon-cutover-redundancy.md). `ad85886e67`. The source wrapper and MON fixture now share each literal, including escaped duplicate keys. Typed receiver envelopes and error expectations remain independent.
- [AUD-0213 MON cutover — Tests](./audits/closed_audits/AUD-0213-mon-cutover-tests.md). `ad85886e67`. Added host-required parent and text-default rejection, positional common-to-payload routing with duplicate detection, and encoder expansion controls for both groups.
- [AUD-0214 MON cutover — Style](./audits/closed_audits/AUD-0214-mon-cutover-style.md). `ad85886e67`. Restore supplied-field paths to a saved parent length. Default completion moves owned field and variant names back into the output. Supplied output-label exhaustion stays at the parent constructor.
- [AUD-0215 MON cutover — Comments](./audits/closed_audits/AUD-0215-mon-cutover-comments.md). `ad85886e67`. FieldView documents why an empty payload still selects argument diagnostics.

- [AUD-0216 MON cutover — Documentation](./audits/closed_audits/AUD-0216-mon-cutover-documentation.md). No findings at `ead2d112a6`. Examples and rendered guidance agree on the 0.2.0 grammar, explicit Rust schemas, completed defaults and the source/data boundary.

- Syntax Phase 10 exit: [AUD-0203 Diagnostics](./audits/closed_audits/AUD-0203-custom-types-diagnostics.md). `d1febb4dd6`. Preserved source-owned declaration labels and bounded imported or generated origin names, earlier capture sites, authored variant spellings, operation-specific guidance, and consumer-side budget attribution. Imported donor fields without an owned site carry names rather than fabricated labels.
- Syntax Phase 10 exit: [AUD-0204 Performance](./audits/closed_audits/AUD-0204-custom-types-performance.md). `d1febb4dd6`. Reuse the common lookup, borrow constructor slots and guard selections, and attach defaults to published identities. The cost findings were structural, not timing claims.
- Syntax Phase 10 exit: [AUD-0205 Redundancy](./audits/closed_audits/AUD-0205-custom-types-redundancy.md). `d1febb4dd6`. One field lookup and ordered constructor view, staged imported identity reuse, one blueprint restoration owner and option-only detached extraction. Choice payloads use projected places.
- Syntax Phase 10 exit: [AUD-0206 Tests](./audits/closed_audits/AUD-0206-custom-types-tests.md). `d1febb4dd6`. Required inline and named children, hidden specialisations, map and generic boundaries, precise capture reasons and cycle-family selection have independent controls.
- Syntax Phase 10 exit: [AUD-0207 Style](./audits/closed_audits/AUD-0207-custom-types-style.md). `d1febb4dd6`. Mutable-place classification has one owner. Capture registration names the guard and body authority explicitly.
- Syntax Phase 10 exit: [AUD-0208 Comments](./audits/closed_audits/AUD-0208-custom-types-comments.md). `d1febb4dd6`. Corrected scheduled default, inherited constructor, selector, guarded dispatch, retained template, folded layout and allocation-reference explanations.
- Syntax Phase 10 exit: [AUD-0209 Documentation](./audits/closed_audits/AUD-0209-custom-types-documentation.md). `d1febb4dd6`. Progress and style guidance distinguish received literals, source contextual variants and common capture renames from MON and Unicode deferrals.

`just validate` passed 10,341 Rust outcomes, 4,452 project outcomes and the docs check. `just clippy-features`, `just boracle` and `just test-honesty-audit` passed (337 advisories, no hard or integrity violations). `target/debug/moth tests --case <id> --terse` covered 186 projects and 218 outcomes; 48 selected projects passed 55 release outcomes. `target/debug/moth build docs --release` produced 95 files; inspected Progress and style guidance.

- Syntax Phase 9 exit: [AUD-0196 Diagnostics](./audits/closed_audits/AUD-0196-braced-control-flow-diagnostics.md). `e1bdf6f9bd`. Separate executable semicolons, retain loop ownership through guards, distinguish channel operands, use a neutral head boundary and label the stopping token.
- Syntax Phase 9 exit: [AUD-0197 Performance](./audits/closed_audits/AUD-0197-braced-control-flow-performance.md). `e1bdf6f9bd`. Bound newline lookahead to the current run. There is no persistent cache or token loss.
- Syntax Phase 9 exit: [AUD-0198 Redundancy](./audits/closed_audits/AUD-0198-braced-control-flow-redundancy.md). `e1bdf6f9bd`. Share binary and ordered publication, remove the fallback index and ordinary predicate wrapper, and give lexical readiness checks one binding stack.
- Syntax Phase 9 exit: [AUD-0199 Tests](./audits/closed_audits/AUD-0199-braced-control-flow-tests.md). `e1bdf6f9bd`. Require ordered runtime effects, mandatory fallback, both closure hosts and forbidden readiness hosts. Admit independent guard effects and reject replacement through an alias.
- Syntax Phase 9 exit: [AUD-0200 Style](./audits/closed_audits/AUD-0200-braced-control-flow-style.md). `e1bdf6f9bd`. Represent one scheduled initializer operation and use a common name for ordinary and recovery arm scans.
- Syntax Phase 9 exit: [AUD-0201 Comments](./audits/closed_audits/AUD-0201-braced-control-flow-comments.md). `e1bdf6f9bd`. Correct wait ownership, receiver completion and declaration punctuation guidance.
- Syntax Phase 9 exit: [AUD-0202 Documentation](./audits/closed_audits/AUD-0202-braced-control-flow-documentation.md). `e1bdf6f9bd`. Align executable scopes, constant decisions, highlighted words and feature lane claims with current support.

Syntax Phase 9 verification at `e1bdf6f9bd`: `just validate` passed (10,261 Rust outcomes, 4,410 project outcomes and clean docs). `just clippy-features` and all 28 counter-enabled TIR preparation tests passed. `just test-honesty-audit` reported 337 advisories and no hard or integrity violations. `target/debug/moth build docs --release` produced 95 files. Independent correctness review and follow-up covered depth and retained scans, channel scope including inline catches, constant suspension, guard effects, borrow protection and private failure splitting. Limitations: no runtime Channels, editor host, exhaustive target matrix or merge qualification.

- Syntax Phase 7 exit: [AUD-0175 Diagnostics](./audits/closed_audits/AUD-0175-folded-maps-diagnostics.md). `965e9f69da`. Const-function refusals name the unsupported operation and duplicate map keys point at the earlier key.

- Syntax Phase 7 exit: [AUD-0176 Performance](./audits/closed_audits/AUD-0176-folded-maps-performance.md). `965e9f69da`. Folded the const-body check into the content walk. Matched controls moved by -1.9% to +0.4%.

- Syntax Phase 7 exit: [AUD-0177 Redundancy](./audits/closed_audits/AUD-0177-folded-maps-redundancy.md). `965e9f69da`. Public folded maps reuse the generic map entry.

- Syntax Phase 7 exit: [AUD-0178 Tests](./audits/closed_audits/AUD-0178-folded-maps-tests.md). `965e9f69da`. Map order, key mutation, HIR identity, key locations and graph accounting have independent oracles. Two-route identity stays with its existing witness.

- Syntax Phase 7 exit: [AUD-0179 Style](./audits/closed_audits/AUD-0179-folded-maps-style.md). `965e9f69da`. No findings. New map arms sit beside their collection and record equivalents.

- Syntax Phase 7 exit: [AUD-0180 Comments](./audits/closed_audits/AUD-0180-folded-maps-comments.md). `965e9f69da`. Corrected the MON parity explanation of folded maps.

- Syntax Phase 7 exit: [AUD-0181 Documentation](./audits/closed_audits/AUD-0181-folded-maps-documentation.md). `965e9f69da`. The Const functions reference states the map pass-through and construction boundary.

- Syntax Phase 8 exit: [AUD-0182 Diagnostics](./audits/closed_audits/AUD-0182-typed-template-publication-diagnostics.md). `e3d0d73151`. Donor and conflict sites label imported wrappers at their donor slots through aliases, guard children, composed owners and nested decorators.

- Syntax Phase 8 exit: [AUD-0183 Performance](./audits/closed_audits/AUD-0183-typed-template-publication-performance.md). `e3d0d73151`. Published template sites are charged in the const execution budget and ordered runs publish once.

- Syntax Phase 8 exit: [AUD-0184 Redundancy](./audits/closed_audits/AUD-0184-typed-template-publication-redundancy.md). `e3d0d73151`. Mixed-config leftovers are gone and the default-template sidecar and nonportable refusal path are deleted.

- Syntax Phase 8 exit: [AUD-0185 Tests](./audits/closed_audits/AUD-0185-typed-template-publication-tests.md). `e3d0d73151`. Parity, rejection lines, directory mode, lowering copy reads and ancestry evaluation counts have independent oracles.

- Syntax Phase 8 exit: [AUD-0186 Style](./audits/closed_audits/AUD-0186-typed-template-publication-style.md). `e3d0d73151`. The const-template payload is boxed and harvest sites live in the layout walk.

- Syntax Phase 8 exit: [AUD-0187 Comments](./audits/closed_audits/AUD-0187-typed-template-publication-comments.md). `e3d0d73151`. No findings. Pattern, site, replay and deletion comments match current ownership.

- Syntax Phase 8 exit: [AUD-0188 Documentation](./audits/closed_audits/AUD-0188-typed-template-publication-documentation.md). `e3d0d73151`. No findings. Progress, roadmap, overview and index match typed publication and the imported text-insert limit.

- Syntax Phase 8B exit: [AUD-0189 Diagnostics](./audits/closed_audits/AUD-0189-structural-slot-composition-diagnostics.md). `c2e9ce55b8`. Correct slot-loop sites and labels, mandatory binding and valid repairs.

- Syntax Phase 8B exit: [AUD-0190 Performance](./audits/closed_audits/AUD-0190-structural-slot-composition-performance.md). `c2e9ce55b8`. Drop replay-only sequence nodes and empty-key buckets. Six matched probes reduced node counts without increasing allocation calls.

- Syntax Phase 8B exit: [AUD-0191 Redundancy](./audits/closed_audits/AUD-0191-structural-slot-composition-redundancy.md). `c2e9ce55b8`. Remove the runtime classifier, draft and summary residue. Simplify receiver detection and key spans.

- Syntax Phase 8B exit: [AUD-0192 Tests](./audits/closed_audits/AUD-0192-structural-slot-composition-tests.md). `c2e9ce55b8`. Restore distinct runtime, aggregate and V1 witnesses. Retire duplicate fixtures with surviving assertions.

- Syntax Phase 8B exit: [AUD-0193 Style](./audits/closed_audits/AUD-0193-structural-slot-composition-style.md). `c2e9ce55b8`. Separate type detection from cursor movement and place surviving tests with their owners.

- Syntax Phase 8B exit: [AUD-0194 Comments](./audits/closed_audits/AUD-0194-structural-slot-composition-comments.md). `c2e9ce55b8`. Correct view, capture, planning, keyword and fixture comments and document test module boundaries.

- Syntax Phase 8B exit: [AUD-0195 Documentation](./audits/closed_audits/AUD-0195-structural-slot-composition-documentation.md). `c2e9ce55b8`. Distinguish stored child grouping from element count and explain the implicit Markdown boundary.

Syntax Phase 8B verification at `c2e9ce55b8`: `just validate` passed (10,249 Rust test outcomes and 4,389 project outcomes, docs clean). `just test-honesty-audit` reported no hard or integrity findings. `cargo check -p moth --lib --features benchmark_counters`, `target/debug/moth build docs --release` and the native Tree-sitter `npm run validate` with Node 24.21.0 and npm 11.19.0 passed. ExitSlotIntegration and ExitSlotConsumers reviewed the combined changes. Editor Wasm, VS Code hosts and merge qualification were not run. The VS Code tokenisation test requires a different host revision. The pre-existing two header-test Clippy warnings remain outside this checkpoint.

- Syntax Phase 6 exit: [AUD-0168 Diagnostics](./audits/closed_audits/AUD-0168-template-receiver-replay-diagnostics.md). `a20017b1e8`. No findings. Receiver mismatches keep both types and the inspected edge reports trailing tokens at their span.

- Syntax Phase 6 exit: [AUD-0169 Performance](./audits/closed_audits/AUD-0169-template-receiver-replay-performance.md). `a20017b1e8`. No findings. Plan-wide wrapper-set reuse adds no scans. Matched debug counters are unchanged.

- Syntax Phase 6 exit: [AUD-0170 Redundancy](./audits/closed_audits/AUD-0170-template-receiver-replay-redundancy.md). `a20017b1e8`. No findings. The direct-child rule removed the wrapper lending chain and its parallel state.

- Syntax Phase 6 exit: [AUD-0171 Tests](./audits/closed_audits/AUD-0171-template-receiver-replay-tests.md). `a20017b1e8`. No findings. Nested fills have exact output and capacity oracles beside named and shared-head controls.

- Syntax Phase 6 exit: [AUD-0172 Style](./audits/closed_audits/AUD-0172-template-receiver-replay-style.md). `a20017b1e8`. Named the two decisions behind the runtime handoff early return.

- Syntax Phase 6 exit: [AUD-0173 Comments](./audits/closed_audits/AUD-0173-template-receiver-replay-comments.md). `a20017b1e8`. Removed the stale equivalence claim from the wrapper-set module header.

- Syntax Phase 6 exit: [AUD-0174 Documentation](./audits/closed_audits/AUD-0174-template-receiver-replay-documentation.md). `a20017b1e8`. No findings. The direct-child rule matches canonical owners, executable probes and rendered output.

- Syntax Phase 6: [AUD-0161 Diagnostics](./audits/closed_audits/AUD-0161-template-receiver-replay-diagnostics.md). `267827cb9a`. All three receiver mismatches report both types. The typed reason, primary range and declaration label are unchanged.

- Syntax Phase 6: [AUD-0162 Performance](./audits/closed_audits/AUD-0162-template-receiver-replay-performance.md). `267827cb9a`. Distinct slot sites reuse the resolved conditional set, not source attachments. Matched traversal and copy counts are unchanged.

- Syntax Phase 6: [AUD-0164 Tests](./audits/closed_audits/AUD-0164-template-receiver-replay-tests.md). `267827cb9a`. Copied pending text, retained control summaries, generic Markdown calls and overflow sites have independent oracles.

- Syntax Phase 6: [AUD-0165 Style](./audits/closed_audits/AUD-0165-template-receiver-replay-style.md). `267827cb9a`. Seven fixes cover failure lanes, signature clarity, named intake and replay state, guard order, declaration cursors and prose. Three proposed extractions were rejected.

- Syntax Phase 6: [AUD-0166 Comments](./audits/closed_audits/AUD-0166-template-receiver-replay-comments.md). `267827cb9a`. Verified insert-child projection, retained prefix boundaries and inherited wrapper emission.

- Syntax Phase 6: [AUD-0167 Documentation](./audits/closed_audits/AUD-0167-template-receiver-replay-documentation.md). `267827cb9a`. Verified rendered code markup, application versus child decoration and explicit freshness qualifiers.

- Syntax Phase 6: [AUD-0163 Redundancy](./audits/closed_audits/AUD-0163-template-receiver-replay-redundancy.md). `267827cb9a`. No findings. One retained operand owner and shared control-root traversal replace the parallel paths. Pending schemas and completed layouts serve different decisions.

- Syntax Phase 5: [AUD-0155 Tests](./audits/closed_audits/AUD-0155-discarded-operands-tests.md). `45bade7668`. The first unbounded argument wins at column 36. Making only that receiver fit selects its sibling at column 54 in both schedules.
- Syntax Phase 5: [AUD-0157 Comments](./audits/closed_audits/AUD-0157-discarded-operands-comments.md). `45bade7668`. Removed the unconditional eligibility claim from the accessor. The retained field contract distinguishes ordinary and required checks.
- Syntax Phase 5: [AUD-0159 Tests](./audits/closed_audits/AUD-0159-discarded-validation-tests.md). `45bade7668`. No findings. Confirmed sibling-order regression protection.
- Syntax Phase 5: [AUD-0160 Comments](./audits/closed_audits/AUD-0160-discarded-validation-comments.md). `45bade7668`. No findings. The field and both consumers agree.

- Syntax Phase 5: [AUD-0146 Performance](./audits/closed_audits/AUD-0146-template-boundaries-performance.md). `57dda1eb78`. Only static non-entry proof is shared within one initializer, keyed by exact view, body and head. A changing selector executes four times and calls the selected value once. Matched debug checks with repeated inactive receivers support retaining the narrow index, not a throughput claim. Ordinary guard-only operands bypass const-only work. Operand discovery and shared header eligibility keep expression depth off the native stack.
- Syntax Phase 5: [AUD-0148 Tests](./audits/closed_audits/AUD-0148-template-boundaries-tests.md). `57dda1eb78`. Both selector and range expressions now contain independent fixed applications. Fitting twins enter no calls. Unknown and oversized returns give one diagnostic at the opening bracket. The latter must report capacity two and bound three, not the literal result.
- Syntax Phase 5: [AUD-0150 Comments](./audits/closed_audits/AUD-0150-template-boundaries-comments.md). `57dda1eb78`. The payload-range comment names preparation and static proof rather than preparation alone. Loop-header sites accompany the expressions supplied by the caller, structural or effective.
- Syntax Phase 5: [AUD-0152 Diagnostics](./audits/closed_audits/AUD-0152-discarded-operands-diagnostics.md). `57dda1eb78`. No findings. Ordinary casts pass, required casts and deep controls keep their first source diagnostic.
- Syntax Phase 5: [AUD-0153 Performance](./audits/closed_audits/AUD-0153-discarded-operands-performance.md). `57dda1eb78`. No findings. Scoped static proof reuse and iterative traversal verified.
- Syntax Phase 5: [AUD-0154 Redundancy](./audits/closed_audits/AUD-0154-discarded-operands-redundancy.md). `57dda1eb78`. No findings. Deleted recursion has no adapter. Discovery, eligibility and constant membership serve distinct consumers.
- Syntax Phase 5: [AUD-0156 Style](./audits/closed_audits/AUD-0156-discarded-operands-style.md). `57dda1eb78`. No findings. Proof identity and expression child policies remain explicit.
- Syntax Phase 5: [AUD-0158 Documentation](./audits/closed_audits/AUD-0158-discarded-operands-documentation.md). `57dda1eb78`. No findings. Runtime and required cast support is distinguished in source and rendered progress.

- Syntax Phase 5: [AUD-0140 Redundancy](./audits/closed_audits/AUD-0140-template-corrections-redundancy.md). `aa633530c6`. `finish_ordinary_template` tests the installed context against the intake, still validates capacity and tries folding. An unchanged runtime view keeps its expression. A required argument still goes through materialisation; both schedules preserve the skipped call, and the selected twin diagnoses division by zero.
- Syntax Phase 5: [AUD-0142 Style](./audits/closed_audits/AUD-0142-template-corrections-style.md). `aa633530c6`. The numeric eligibility predicate compares the two changed positions separately from root ownership. Required content retains priority and Dec power still owns exponent validation. Independent static inspection confirmed the unchanged fold boundary.
- Syntax Phase 5: [AUD-0144 Documentation](./audits/closed_audits/AUD-0144-template-corrections-documentation.md). `aa633530c6`. The canonical control-flow page, progress and compiler design now distinguish entry capture from checking a presence-only positional. The exact HTML fixture adds `#;;#Yxx;posxx;pos/`: neither source runs at zero, only the value-consuming source runs on entry. Both schedules pass the guard-only case and reject the consumed division on entry.
- Syntax Phase 5: [AUD-0145 Diagnostics](./audits/closed_audits/AUD-0145-template-boundaries-diagnostics.md). `aa633530c6`. No findings. Capacity failures keep their application spans and negative twins preserve first refusals.
- Syntax Phase 5: [AUD-0147 Redundancy](./audits/closed_audits/AUD-0147-template-boundaries-redundancy.md). `aa633530c6`. No findings. Unchanged views reuse expressions, and proof modes have distinct obligations.
- Syntax Phase 5: [AUD-0149 Style](./audits/closed_audits/AUD-0149-template-boundaries-style.md). `aa633530c6`. No findings. Confirmed operand eligibility, root fold ownership and independent capture duties.
- Syntax Phase 5: [AUD-0151 Documentation](./audits/closed_audits/AUD-0151-template-boundaries-documentation.md). `aa633530c6`. No findings. Rendered control-flow, fixed collection and progress passages agree with selected and skipped twins.

- Syntax Phase 5: [AUD-0131 Diagnostics](./audits/closed_audits/AUD-0131-template-staging-diagnostics.md). `9561ad5789`. Twenty-four overlapping cases point once at the callee with the directive reason. Removing `#` is no longer suggested there. Direct local calls retain the local reason and the literal and completed-value controls pass.
- Syntax Phase 5: [AUD-0132 Performance](./audits/closed_audits/AUD-0132-template-staging-performance.md). `9561ad5789`. The ordinary runtime arithmetic chain has two rather than four post-rewrite fold walks (10 versus 22 expression visits by trace); the four-site flat template adds one override rather than four. The late pending-proof index replaces scans per construction. Structural counts only, not throughput. Wider nested-call opportunities are tracked separately in the bug queue.
- Syntax Phase 5: [AUD-0133 Redundancy](./audits/closed_audits/AUD-0133-template-staging-redundancy.md). `9561ad5789`. Immediate ordinary publication reuses its exact Value preparation. Required-to-value transitions, effective overlay changes and executable-aware preparation still run separately. The outer evaluator now owns the mixed root fold after provenance attachment.
- Syntax Phase 5: [AUD-0134 Tests](./audits/closed_audits/AUD-0134-template-staging-tests.md). `9561ad5789`. Competing named, method and deferred failures, metered calls and exact HTML `123` distinguish execution from delivery. Hidden arguments produce `X` with one call. Entry, omission and guard-only controls distinguish zero from non-emitting iterations. Repeated `33` values, 21/22 capacity proofs and `[7,2]` versus `[7,7,2]` are asserted.
- Syntax Phase 5: [AUD-0135 Style](./audits/closed_audits/AUD-0135-template-staging-style.md). `9561ad5789`. Lost call scheduling uses a structured compiler invariant at AST construction. The cited callers import staging types and operations rather than hiding argument order in repeated module paths.
- Syntax Phase 5: [AUD-0136 Comments](./audits/closed_audits/AUD-0136-template-staging-comments.md). `9561ad5789`. Rebuild distinguishes owned unresolved text slots from local identities; preparation explains both discarded-argument eligibility and const-only loop checks. No policy changes.
- Syntax Phase 5: [AUD-0137 Documentation](./audits/closed_audits/AUD-0137-template-staging-documentation.md). `9561ad5789`. The control reference, compiler design and progress distinguish loop header evaluation from first-entry capture and first output. Both declaration schedules and the loop integration primary agree.
- Syntax Phase 5: [AUD-0138 Diagnostics](./audits/closed_audits/AUD-0138-template-corrections-diagnostics.md). `9561ad5789`. No findings. Verified directive precedence, placement, static zero and pending-proof attribution.
- Syntax Phase 5: [AUD-0139 Performance](./audits/closed_audits/AUD-0139-template-corrections-performance.md). `9561ad5789`. No findings. Verified one lazy exact-key index and deterministic ordered drain instead of a whole-list scan at every retirement. Structural comparison only.
- Syntax Phase 5: [AUD-0141 Tests](./audits/closed_audits/AUD-0141-template-corrections-tests.md). `9561ad5789`. No findings. Traced authored failures, metered calls, exact values, paired capacity and pending-order regressions.
- Syntax Phase 5: [AUD-0143 Comments](./audits/closed_audits/AUD-0143-template-corrections-comments.md). `9561ad5789`. No findings. Verified portable slot and const-validation comments against both producers and consumers.

- Syntax Phase 5: [AUD-0124 Diagnostics](./audits/closed_audits/AUD-0124-template-completion-diagnostics.md). Independently verified at `f5b9288c1f`. Static and selected capacity diagnostics moved to the receiver. Ten paired direct, forwarded, guard and nested witnesses retain the same 3 > 2 proof and one MOTH-SYNTAX-0016; fitting and exact opening spans have regression coverage.
- Syntax Phase 5: [AUD-0125 Performance](./audits/closed_audits/AUD-0125-template-completion-performance.md). Independently verified at `f5b9288c1f`. A rebuild shares child summaries only within its immutable input. Arbitrary roots still validate. Ordered operands choose one schedule and restore slot order. Constant rows bypass registry and rewrite setup. No timing claim.
- Syntax Phase 5: [AUD-0126 Redundancy](./audits/closed_audits/AUD-0126-template-completion-redundancy.md). Independently verified at `f5b9288c1f`. Removed duplicate state in style completion, the inference output copy and the second step search. Cursor and completed construction facts survive suspension. Resumed collection and range results remain covered.
- Syntax Phase 5: [AUD-0127 Tests](./audits/closed_audits/AUD-0127-template-completion-tests.md). Independently verified at `f5b9288c1f`. Membership [1,4,2,5] and three entries distinguish the two defaults. Absent and present captures, mandatory discarded declarations, and exactly one opener rejection on inferred match distinguish the failure paths. An I32 head cannot stand for Char: the corrected String slot uses content interpolation and a closed application, with a success twin and exact execution count.
- Syntax Phase 5: [AUD-0128 Style](./audits/closed_audits/AUD-0128-template-completion-style.md). Independently verified at `f5b9288c1f`. The two invariants now use the structured compiler bug channel. Required declaration ownership and discarded selection are separate. The previous Boolean policy and EagerValue path have no remaining callers.
- Syntax Phase 5: [AUD-0129 Comments](./audits/closed_audits/AUD-0129-template-completion-comments.md). Independently verified at `f5b9288c1f`. Registry readiness, operand scheduling and slot restoration, local versus portable projection and delimiter ownership now agree with their implementation.
- Syntax Phase 5: [AUD-0130 Documentation](./audits/closed_audits/AUD-0130-template-completion-documentation.md). No documentation findings at `4929e206f6`. The separate ordinary argument precedence lead is a correctness issue.

- Syntax Phase 4 final test refresh: [AUD-0123 Tests](./audits/closed_audits/AUD-0123-bracket-corrections-tests.md). The missing-value control crosses a newline after the access marker. Independent replay confirmed both layouts identify the same call.

- Syntax Phase 4 corrections: [AUD-0115 Diagnostics](./audits/closed_audits/AUD-0115-bracket-operands-diagnostics.md), [AUD-0117 Redundancy](./audits/closed_audits/AUD-0117-bracket-operands-redundancy.md), [AUD-0118 Tests](./audits/closed_audits/AUD-0118-bracket-operands-tests.md), [AUD-0120 Comments](./audits/closed_audits/AUD-0120-bracket-operands-comments.md) and [AUD-0122 Diagnostics refresh](./audits/closed_audits/AUD-0122-bracket-corrections-diagnostics.md). Independent replay verified the correct enclosing opener, unlabelled strays, missing values after prefixes and actual fixed Byte payload. Separate review traced both parser paths, the displaced cases and test-owner notes.

- Syntax Phase 4: [AUD-0116 Performance](./audits/closed_audits/AUD-0116-bracket-operands-performance.md), [AUD-0119 Style](./audits/closed_audits/AUD-0119-bracket-operands-style.md) and [AUD-0121 Documentation](./audits/closed_audits/AUD-0121-bracket-operands-documentation.md). No findings for the immediate bracket operand boundary at `05aa643c60`.

- Wiring retirement Phase 0: [AUD-0065 Diagnostics](./audits/closed_audits/AUD-0065-wiring-baseline-diagnostics.md), [AUD-0066 Performance](./audits/closed_audits/AUD-0066-wiring-baseline-performance.md), [AUD-0067 Redundancy](./audits/closed_audits/AUD-0067-wiring-baseline-redundancy.md), [AUD-0068 Tests](./audits/closed_audits/AUD-0068-wiring-baseline-tests.md), [AUD-0069 Style](./audits/closed_audits/AUD-0069-wiring-baseline-style.md), [AUD-0070 Comments](./audits/closed_audits/AUD-0070-wiring-baseline-comments.md) and [AUD-0071 Documentation](./audits/closed_audits/AUD-0071-wiring-baseline-documentation.md). Corrected the pre-removal owner and coverage map, clarified probe and baseline scope, and independently verified ordinary diagnostic controls and the Slice handoff. No production code or registered fixture changed.
- Wiring retirement Phase 1: [AUD-0072 Diagnostics](./audits/closed_audits/AUD-0072-wiring-removal-diagnostics.md), [AUD-0073 Performance](./audits/closed_audits/AUD-0073-wiring-removal-performance.md), [AUD-0074 Redundancy](./audits/closed_audits/AUD-0074-wiring-removal-redundancy.md), [AUD-0075 Tests](./audits/closed_audits/AUD-0075-wiring-removal-tests.md), [AUD-0076 Style](./audits/closed_audits/AUD-0076-wiring-removal-style.md), [AUD-0077 Comments](./audits/closed_audits/AUD-0077-wiring-removal-comments.md) and [AUD-0078 Documentation](./audits/closed_audits/AUD-0078-wiring-removal-documentation.md). Removed the old call-parser context and duplicate retained choice payload, restored three intent comments and independently verified the stronger ordering, visibility and HIR witnesses.
- Wiring retirement Phase 2: [AUD-0079 Diagnostics](./audits/closed_audits/AUD-0079-wiring-phase-2-diagnostics.md), [AUD-0080 Performance](./audits/closed_audits/AUD-0080-wiring-phase-2-performance.md), [AUD-0081 Redundancy](./audits/closed_audits/AUD-0081-wiring-phase-2-redundancy.md), [AUD-0082 Tests](./audits/closed_audits/AUD-0082-wiring-phase-2-tests.md), [AUD-0083 Style](./audits/closed_audits/AUD-0083-wiring-phase-2-style.md), [AUD-0084 Comments](./audits/closed_audits/AUD-0084-wiring-phase-2-comments.md) and [AUD-0085 Documentation](./audits/closed_audits/AUD-0085-wiring-phase-2-documentation.md). Restored required receiver expectations, added an ordinary value-parameter witness, corrected moved fixture metadata and preserved the links to historical evidence. The [official-worktree verification](./evidence/wiring-removal-baseline.md#phase-2-official-worktree-verification) records the passing gates.
- Syntax activation Phase 0: [AUD-0086 Diagnostics](./audits/closed_audits/AUD-0086-syntax-activation-phase-0-diagnostics.md), [AUD-0087 Performance](./audits/closed_audits/AUD-0087-syntax-activation-phase-0-performance.md), [AUD-0088 Redundancy](./audits/closed_audits/AUD-0088-syntax-activation-phase-0-redundancy.md), [AUD-0089 Tests](./audits/closed_audits/AUD-0089-syntax-activation-phase-0-tests.md), [AUD-0090 Style](./audits/closed_audits/AUD-0090-syntax-activation-phase-0-style.md), [AUD-0091 Comments](./audits/closed_audits/AUD-0091-syntax-activation-phase-0-comments.md) and [AUD-0092 Documentation](./audits/closed_audits/AUD-0092-syntax-activation-phase-0-documentation.md). Corrected stage ownership and migration dispositions, isolated the malformed benchmark and verified exact wrappers, held field and raw artifact controls. No grammar changed.
- Syntax Phase 1: [AUD-0093 Diagnostics](./audits/closed_audits/AUD-0093-syntax-phase-1-diagnostics.md), [AUD-0094 Performance](./audits/closed_audits/AUD-0094-syntax-phase-1-performance.md), [AUD-0095 Redundancy](./audits/closed_audits/AUD-0095-syntax-phase-1-redundancy.md), [AUD-0096 Tests](./audits/closed_audits/AUD-0096-syntax-phase-1-tests.md), [AUD-0097 Style](./audits/closed_audits/AUD-0097-syntax-phase-1-style.md), [AUD-0098 Comments](./audits/closed_audits/AUD-0098-syntax-phase-1-comments.md) and [AUD-0099 Documentation](./audits/closed_audits/AUD-0099-syntax-phase-1-documentation.md). Reused current header classification, removed unused arm candidate state and skipped unnecessary newline scans. Independently verified the comment correction and retained the exact malformed `must` diagnostic. [Matched evidence](./evidence/syntax-phase-1-structural-boundaries.md).
- Syntax Phase 2: [AUD-0100 Diagnostics](./audits/closed_audits/AUD-0100-syntax-phase-2-diagnostics.md), [AUD-0101 Performance](./audits/closed_audits/AUD-0101-syntax-phase-2-performance.md), [AUD-0102 Redundancy](./audits/closed_audits/AUD-0102-syntax-phase-2-redundancy.md), [AUD-0103 Tests](./audits/closed_audits/AUD-0103-syntax-phase-2-tests.md), [AUD-0104 Style](./audits/closed_audits/AUD-0104-syntax-phase-2-style.md), [AUD-0105 Comments](./audits/closed_audits/AUD-0105-syntax-phase-2-comments.md) and [AUD-0106 Documentation](./audits/closed_audits/AUD-0106-syntax-phase-2-documentation.md). Independently verified a required opener span, validation-order intent, sparse positional key routing and the authored effect trace in a retained map. [Matched evidence](./evidence/syntax-phase-2-construction.md).
- Syntax Phase 3: [AUD-0107 Diagnostics](./audits/closed_audits/AUD-0107-syntax-phase-3-diagnostics.md), [AUD-0108 Performance](./audits/closed_audits/AUD-0108-syntax-phase-3-performance.md), [AUD-0109 Redundancy](./audits/closed_audits/AUD-0109-syntax-phase-3-redundancy.md), [AUD-0110 Tests](./audits/closed_audits/AUD-0110-syntax-phase-3-tests.md), [AUD-0111 Style](./audits/closed_audits/AUD-0111-syntax-phase-3-style.md), [AUD-0112 Comments](./audits/closed_audits/AUD-0112-syntax-phase-3-comments.md) and [AUD-0113 Documentation](./audits/closed_audits/AUD-0113-syntax-phase-3-documentation.md). Independently verified writer labels, minimal capture, alias identity, explicit copy and retained-parameter facts. See [Phase 3 evidence](./evidence/syntax-phase-3-publication-and-operands.md).
- [AUD-0044: Stage 0 source discovery comments](./audits/closed_audits/AUD-0044-stage0-discovery-comments.md)
- [AUD-0049: Source database performance](./audits/closed_audits/AUD-0049-source-database-performance.md)
- [AUD-0050: Source database comments](./audits/closed_audits/AUD-0050-source-database-comments.md)
- [AUD-0032: JS runtime helper comments](./audits/closed_audits/AUD-0032-js-runtime-comments.md)
- [AUD-0040: Dev server comments](./audits/closed_audits/AUD-0040-dev-server-comments.md)
- [AUD-0056: Public interface projection comments](./audits/closed_audits/AUD-0056-public-interface-comments.md)
- [AUD-0048: Diagnostic rendering comments](./audits/closed_audits/AUD-0048-diagnostic-render-comments.md)
- [AUD-0025: Numeric proof side-table style](./audits/closed_audits/AUD-0025-numeric-proofs-style.md)
- [AUD-0024: Numeric proof side-table comments](./audits/closed_audits/AUD-0024-numeric-proofs-comments.md)
- [AUD-0022: Numeric proof side-table redundancy](./audits/closed_audits/AUD-0022-numeric-proofs-redundancy.md)
- [AUD-0028: Directive implementation redundancy](./audits/closed_audits/AUD-0028-directive-implementation-redundancy.md)
- [AUD-0027: Host contract redundancy](./audits/closed_audits/AUD-0027-host-contract-redundancy.md)
- [AUD-0026: HTML runtime-glue assembly redundancy](./audits/closed_audits/AUD-0026-runtime-glue-redundancy.md)
- [AUD-0001: Redundancy across integration and unit test support](./audits/closed_audits/AUD-0001-test-support-redundancy.md)
- [AUD-0002: Stage 0 source discovery and preparation performance](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md)
- [AUD-0003: Runtime assertion messages and call-argument consolidation](./audits/closed_audits/AUD-0003-runtime-assertion-messages-call-arguments.md)
- [AUD-0004: Audit scope registry coverage and ownership](./audits/closed_audits/AUD-0004-audit-scope-registry-coverage.md)
- [AUD-0005: Tokenizer correctness](./audits/closed_audits/AUD-0005-tokenizer-correctness.md)
- [AUD-0006: Frontend symbol and path interning correctness](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md)
- [AUD-0007: Numeric profile boundary correctness](./audits/closed_audits/AUD-0007-numeric-profile-boundary-correctness.md)
- [AUD-0008: Numeric boundary regression tests](./audits/closed_audits/AUD-0008-numeric-boundary-regression-tests.md)
- [AUD-0009: MON source parity correctness](./audits/closed_audits/AUD-0009-mon-source-parity-correctness.md)
- [AUD-0010: MON syntax parity tests](./audits/closed_audits/AUD-0010-mon-syntax-parity-tests.md)
- [AUD-0011: MON reader trivia-walk redundancy](./audits/closed_audits/AUD-0011-mon-reader-redundancy.md)
- [AUD-0012: Optional defaults correctness](./audits/closed_audits/AUD-0012-optional-defaults-correctness.md)
- [AUD-0013: MON source parity spacing correctness](./audits/closed_audits/AUD-0013-mon-source-parity-spacing-correctness.md)
- [AUD-0014: Tokenizer line-break predicate redundancy](./audits/closed_audits/AUD-0014-tokenizer-line-break-redundancy.md)
- [AUD-0015: MON schema preparation redundancy](./audits/closed_audits/AUD-0015-mon-schema-preparation-redundancy.md)
- [AUD-0016: Empty-container documentation correctness](./audits/closed_audits/AUD-0016-empty-container-documentation.md)
- [AUD-0017: Statement boundary diagnostics](./audits/closed_audits/AUD-0017-statement-boundary-diagnostics.md)
- [AUD-0018: Source directive parsing](./audits/closed_audits/AUD-0018-source-directive-parsing.md)
- [AUD-0019: Function body parsing](./audits/closed_audits/AUD-0019-function-body-parsing.md)
- [AUD-0020: Backend feature validation](./audits/closed_audits/AUD-0020-backend-feature-validation.md)
- [AUD-0021: Constraint selected-evidence correctness](./audits/closed_audits/AUD-0021-constraints-selected-evidence-correctness.md)
- [AUD-0023: Numeric proof side-table performance](./audits/closed_audits/AUD-0023-numeric-proofs-performance.md)

## Resolution records

- AUD-0044 F01–F07 closed after Stage 0 ownership, traversal and failure comments were corrected. Independent review and exact noncomment comparison passed.

- AUD-0049 closed after ordered registration and insertion stopped allocating unused portable sort keys. UTF-8 preflight, sorted order and native tie-breaking still have their original owners. Source and Stage 0 tests passed. No measured speedup is claimed.

- AUD-0050 F01–F09 closed after source, span, line-index and frozen-context comment corrections. Independent review covered ownership and bounds. Scoped formatting and exact noncomment comparison passed.

- AUD-0032 closed after correction of helper placement, prelude initialisation, console display, fast integer multiplication and binary-float negation comments. Independent source review and a line comparison confirmed that this checkpoint changes Rust comments only.
- AUD-0040 closed after six comment corrections covering watch filtering, module ownership, serial publication, snapshot routing, attempt and artifact generations and rebuild caps. Independent source verification confirmed the operational contracts and comment-only changes. The original rejection of F07 stands.

- AUD-0056 closed after correcting interface ordering, provider binding and projection comments, along with one internal missing-name message. Independent review confirmed the publication and re-export ownership. Scoped formatting and an external-package SDK build and render test passed.

- AUD-0048 closed after correcting the renderer map and four stale claims, and removing redundant forwarding comments. Independent review confirmed the diff changes comments only. Scoped Rust formatting and diff checks passed.

- AUD-0022, AUD-0024 and AUD-0025 were accepted and closed. Discharge and proofs
  share checked interval arithmetic without sharing proof facts. JS lowering,
  helper demand and reachability use one narrowing query. Timing, identity and
  divisor guards now describe the actual contracts. Focused tests and 12
  numeric-proof integration executions passed. The bounded-arithmetic
  fixture's debug and release HTML and JS matched the baseline byte for byte.
  See [AUD-0022](./audits/closed_audits/AUD-0022-numeric-proofs-redundancy.md#resolution-2026-11-24),
  [AUD-0024](./audits/closed_audits/AUD-0024-numeric-proofs-comments.md#resolution-2026-11-24)
  and [AUD-0025](./audits/closed_audits/AUD-0025-numeric-proofs-style.md#resolution-2026-11-24).

- AUD-0028-F01 through F04 were accepted and closed. The directive kind owns
  occurrence eligibility, formatters share one exclusivity rule and published
  routes live only in export mode. Focused compiler tests and both namespaced
  export integration cases passed. See [AUD-0028](./audits/closed_audits/AUD-0028-directive-implementation-redundancy.md#resolution-2026-11-24).

- AUD-0027-F01 and F02 were accepted and closed. Host preflight shares one
  ordered slot comparison and keeps the separate error channel. Requirements
  dropped the redundant facade tie-breaker. Host and compiler requirement
  tests passed. See [AUD-0027](./audits/closed_audits/AUD-0027-host-contract-redundancy.md#resolution-2026-11-24).

- AUD-0026 completed without Redundancy findings at `72330758a`. Reviewed all six HTML external-JS
  runtime-glue modules, their selected-export and wrapper paths, URL and import-map assembly,
  runtime-module emission and the adjacent builder/registry handoffs. Per-entry demand and
  build-wide emission remain distinct, and structural resource URLs have different input and
  ownership contracts from JS module import URLs. Coverage is complete for the defined area.
  The Rust toolchain was unavailable, so no tests or documentation build ran. See
  [AUD-0026](./audits/closed_audits/AUD-0026-runtime-glue-redundancy.md).

- AUD-0023 completed without findings at `e49a166e8`. Sampled `moth check` and HTML-JS
  `moth build` on generated `narrow-chains` workloads of up to 4,096 operations per chain. The
  proof analysis took at most about 0.06% of samples and JS lowering at most 0.7%. Analysis
  during `check` and on discarded generated sidecars were rejected as unmeasured and
  non-simplifying. Coverage is partial: HTML-Wasm was not measured and no allocation probes ran.
  `cargo test -q -p moth --lib numeric_proof` passed. See [AUD-0023](./audits/closed_audits/AUD-0023-numeric-proofs-performance.md).
- AUD-0021 completed without demonstrated in-scope findings at `abc903852`. Reviewed generated
  witness resolution, per-guarantee and per-source-domain labels, release-folded call evidence,
  skipped-code classification and caught-call handling. The implementation handover reported
  `just validate-full` passed, but the independent audit could only run `git diff --check` because
  the Rust toolchain was unavailable. Two pre-existing crashes and one unproven spanless-fold
  profile-parity risk are tracked in `docs/bug-reports.md`. See [AUD-0021](./audits/closed_audits/AUD-0021-constraints-selected-evidence-correctness.md).

- AUD-0017-F01, F02 and F04–F07 were accepted and resolved, and F03 stays rejected. An authored
  nested block in the entry start body (`if`, loop, value `if` or block `catch`) that reaches EOF
  unclosed now reports `MOTH-SYNTAX-0017` expected `;`, with the opener colon labelled, instead
  of swallowing later statements. Missing function, trait, delimiter and initializer-block
  closers now label the open construct. A `;` that closed an inner block is named only when it
  can be identified exactly. An exhausted expression group reports its `(` rather than byte 0.
  Expected stop tokens render as source spellings rather than `TokenTag(N)`. A missing binary
  operand reports the side the author omitted, and the two tests that pinned the wrong side were
  corrected under F07. After AUD-0019, F04 is defensive: no user source still reaches it, and a
  focused unit test covers it. Each lane was verified independently until a round came back
  clean, followed by a final verifier over the combined tree. The `just validate` result is
  recorded in the closeout commit message. See the [AUD-0017 resolution](./audits/closed_audits/AUD-0017-statement-boundary-diagnostics.md#resolution-2026-11-13).

- AUD-0018-F01 and AUD-0018-F02 were accepted and resolved. Source-directive operand capture now
  stops at EOF at any nesting depth, so an unclosed `[`, `(` or `{` operand no longer hangs the
  compiler. On a real EOF token it reports the shared unclosed-delimiter diagnostic
  (`MOTH-SYNTAX-0022` for templates, `MOTH-SYNTAX-0017` otherwise). A known directive in a
  choice-variant, member-list or post-type declaration-shell position now reports a
  `MOTH-SYNTAX-0021` placement diagnostic through one shared rejection path, instead of the
  generic unexpected-token error. Three independent verification rounds ended clean. The
  coordinator retargeted the statement-position regression case after round 2 so that it
  reaches the statement capture. The `just validate` result is recorded in the closeout commit
  message. See the [AUD-0018 resolution](./audits/closed_audits/AUD-0018-source-directive-parsing.md#resolution-2026-11-13).

- AUD-0019-F01 and linked AUD-0019-F02 were accepted and resolved by making function-body
  capture nesting-aware. A `;` closes, and a block header opens, only at top-level nesting, so an
  illegal `;` inside a call stays in the body and is reported at its own span. Collection and
  map literal entries now reject `;` instead of silently discarding the rest of the entry, which
  also replaces a `MOTH-INFRA-0001` for `{; 1}`. An unclosed group before the function closer
  now reports the missing `)` or `}` at EOF. That was an accepted trade-off, and two tests were
  re-pinned under F02. Two independent verification rounds ended clean with the full library
  and integration suites. The `just validate` result is recorded in the closeout commit
  message. See the [AUD-0019 resolution](./audits/closed_audits/AUD-0019-function-body-parsing.md#resolution-2026-11-13).

- AUD-0020-F01 was accepted and resolved by gating reachable payload-free variant constructions
  (unit choice variants and `Option` `none`) in the HTML-Wasm shapes gate with the new
  `PayloadFreeVariantValues` reason, so they report `MOTH-RULE-0064` at the authored site
  instead of crashing Wasm lowering. The default assertion-message carrier is skipped
  explicitly. Default and folded messages still build on Wasm and unreachable helpers still
  impose no requirement. An independent verifier re-ran the original probes and the HTML-Wasm
  lane (508/508). The `just validate` result is recorded in the closeout commit message. See the
  [AUD-0020-F01 resolution](./audits/closed_audits/AUD-0020-backend-feature-validation.md#resolution-2026-11-13).

- AUD-0003 completed without outstanding findings. It reviewed runtime assertion-message handling and call-argument consolidation after the feature corrections, including the frontend/HIR handoff, JavaScript and Wasm support boundary and affected tests. The report records the coordinator's passing focused validation and the final auditor's no-findings result at `1d0a68207`. See [AUD-0003](./audits/closed_audits/AUD-0003-runtime-assertion-messages-call-arguments.md).

- AUD-0012-F01 was accepted and resolved by normalising a resolved present default to its declared member type in `signature_member_to_declaration` before that expression becomes the declaration's type carrier. Omission still applies the default. Explicit absence, a present string, an empty string and a typed optional override remain distinct. MON semantics are unchanged. Focused semantic, parity and MON tests passed at `523bcf512`; the exact-tree `just validate-full` result stays outside this index. See the [AUD-0012-F01 report](./audits/closed_audits/AUD-0012-optional-defaults-correctness.md#aud-0012-f01-optional-receivers-with-present-defaults-reject-explicit-optional-values).

- AUD-0013-F01 and AUD-0013-F02 were accepted and resolved by aligning source and MON named/map
  entries with the documented outer-spacing rule, including source line-boundary cases, and by
  enforcing adjacency around `::` in choice construction and patterns. Spaced choice declarations
  remain valid. The 32-case equals parity corpus, reader errors and choice-spacing parity/frontend
  regressions passed with focused package tests and clippy. The exact-tree `just validate-full`
  result is recorded in the closeout commit message. See the [AUD-0013-F01 report](./audits/closed_audits/AUD-0013-mon-source-parity-spacing-correctness.md#aud-0013-f01-source-and-mon-entries-bypass-the-outer-spacing-contract)
  and [AUD-0013-F02 report](./audits/closed_audits/AUD-0013-mon-source-parity-spacing-correctness.md#aud-0013-f02-choice-variant-separator-spacing-differs-between-source-and-mon).

- AUD-0014-F01 was accepted and resolved by routing `character_is_missing_rhs_boundary` through
  the shared `moth_lexical::is_line_break` predicate while retaining its punctuation cases.
  Focused `moth` tests and clippy passed; the exact-tree `just validate-full` result is recorded
  in the closeout commit message. See the [AUD-0014 report](./audits/closed_audits/AUD-0014-tokenizer-line-break-redundancy.md#aud-0014-f01-lexer-boundary-helper-repeats-shared-line-break-policy).

- AUD-0015-F01 was accepted and resolved by removing the unreachable duplicate choice-payload
  default check from `prepare_field`; `prepare_fields` remains the single policy owner. Focused
  `moth-mon` tests and clippy passed; the exact-tree `just validate-full` result is recorded in
  the closeout commit message. See the [AUD-0015 report](./audits/closed_audits/AUD-0015-mon-schema-preparation-redundancy.md#aud-0015-f01-choice-payload-defaults-are-rejected-twice-in-schema-preparation).

- AUD-0016-F01 was accepted and resolved by aligning empty-container references with the accepted
  `{=}`-map / `{}`-collection design while keeping current implementation status separate. The
  documentation gate passed; the exact-tree `just validate-full` result is recorded in the
  closeout commit message. See the [AUD-0016 report](./audits/closed_audits/AUD-0016-empty-container-documentation.md#aud-0016-f01-empty-container-documentation-conflates-current-behavior-with-accepted-design).

- AUD-0009-F01, AUD-0009-F02 and linked AUD-0010-F02 were accepted and resolved by sharing
  the LF/CR logical-line rule, tightening MON constructor payload lookahead to the same logical
  line, and reusing the MON reader's trivia walk under a cursor checkpoint. The lexer grammar
  stayed unchanged; MON's acceptance tightening was recorded. The bounded parity matrix and
  reader tests protect the whitespace and constructor boundaries, exact spans and keyword
  openers; scoped package/parity tests and clippy passed; `just validate-full` passed. See the
  [AUD-0009-F01 triage record](./audits/closed_audits/AUD-0009-mon-source-parity-correctness.md#aud-0009-f01-unicode-horizontal-whitespace-splits-mon-named-entries),
  [AUD-0009-F02 triage record](./audits/closed_audits/AUD-0009-mon-source-parity-correctness.md#aud-0009-f02-mon-constructor-payload-lookahead-crosses-source-line-boundaries),
  [AUD-0010-F02 triage record](./audits/closed_audits/AUD-0010-mon-syntax-parity-tests.md#aud-0010-f02-parity-tests-miss-decisive-token-boundaries-and-receivers)
  and [AUD-0011-F01 triage record](./audits/closed_audits/AUD-0011-mon-reader-redundancy.md#aud-0011-f01-mon-payload-lookahead-duplicates-its-trivia-scanner).

- AUD-0009-F03 was accepted and resolved by charging each rejected label, variant and
  qualifier before copying it into a path or error detail, and charging each schema field once
  before validation. Reserved-name budget regressions failed before the fix; an exact-budget
  nested and payload schema remains accepted. Scoped MON tests and clippy passed; `just validate-full` passed. See the
  [AUD-0009-F03 triage record](./audits/closed_audits/AUD-0009-mon-source-parity-correctness.md#aud-0009-f03-rejected-names-bypass-decoded-byte-accounting-in-diagnostics).

- [AUD-0010-F01: Deferred-feature gap fixtures lack equivalent typed source receivers](./audits/closed_audits/AUD-0010-mon-syntax-parity-tests.md#aud-0010-f01-deferred-feature-gap-fixtures-lack-equivalent-typed-source-receivers) was accepted and resolved by giving the contextual-choice gap a typed `Holder` receiver and the source `{=}` gap a typed runtime binding.
  The source `{=}` case remains a deferred-feature gap. `MapHolder(scores = {})` still reports
  MOTH-TYPE-0002 on the current compiler; that observation is not a defect against the accepted
  design, where `{}` is always a collection. Scoped parity tests and clippy passed;
  `just validate-full` passed. See the [AUD-0016-F01 documentation finding](./audits/closed_audits/AUD-0016-empty-container-documentation.md#aud-0016-f01-empty-container-documentation-conflates-current-behavior-with-accepted-design).

- AUD-0010-F03 was accepted and resolved by adding optional-renamed and inactive-target
  forbidden-dependency fixtures to the existing guard tests. Both passed against unchanged
  production code, so this remained coverage-only. Scoped xtask tests and clippy passed; `just validate-full` passed. See the
  [AUD-0010-F03 triage record](./audits/closed_audits/AUD-0010-mon-syntax-parity-tests.md#aud-0010-f03-dependency-guard-lacks-optional-and-inactive-target-fixtures).

- AUD-0007-F03 and linked AUD-0008-F03 were accepted and resolved by applying the shared
  safe-integer/profile-bound projection to standard external `Error.code` values before creating
  a Moth Error. Generated standard and Int64 fallible wrappers execute in Node: signed endpoints
  and invalid external codes exercise numeric fallback; the source-expression pin was deleted.
  `just validate` passed. See the [Correctness triage record](./audits/closed_audits/AUD-0007-numeric-profile-boundary-correctness.md#aud-0007-f03-standard-profile-external-errors-admit-out-of-domain-errorcode)
  and [Tests triage record](./audits/closed_audits/AUD-0008-numeric-boundary-regression-tests.md#aud-0008-f03-standard-external-error-code-test-pins-a-permissive-expression).

- AUD-0007-F02 and linked AUD-0008-F02 were accepted and resolved by stopping const-template
  Int64 counters at their final valid bound before overflow, treating equal/empty Float bounds
  without an unnecessary progress check, and preserving nonterminal stalled-step diagnostics.
  Int64 extrema/near-end directions and Float32 equal bounds have exact-output integration
  assertions; the negative fixture now requires an actual successor. `just validate` passed.
  See the [Correctness triage record](./audits/closed_audits/AUD-0007-numeric-profile-boundary-correctness.md#aud-0007-f02-int64-const-template-ranges-require-an-overflowed-terminal-successor)
  and [Tests triage record](./audits/closed_audits/AUD-0008-numeric-boundary-regression-tests.md#aud-0008-f02-empty-float-const-range-is-pinned-as-a-non-progress-error).

- AUD-0007-F01 and linked AUD-0008-F01 were accepted and resolved by classifying direct fixed
  scalars (not options) in AST template validation and HIR numeric text lowering, removing the
  unused option-unwrapping helper, adding a source-level optional-U8 rejection fixture and
  asserting direct U8 output. The authored diagnostic is now `MOTH-SYNTAX-0022`; HTML-Wasm's
  feature gate and Byte rejection remain. `just validate` passed. See the
  [Correctness triage record](./audits/closed_audits/AUD-0007-numeric-profile-boundary-correctness.md#aud-0007-f01-optional-fixed-scalars-escape-template-renderability-checks)
  and [Tests triage record](./audits/closed_audits/AUD-0008-numeric-boundary-regression-tests.md#aud-0008-f01-optional-fixed-scalar-template-interpolation-lacks-a-source-diagnostic-owner).

- AUD-0005-F01 was accepted and resolved by deleting the generic-angle spacing suppressors so `<`
  and `>` always enforce `MOTH-SYNTAX-0031`. Template-tag suppressions in non-Normal mode remain.
  Tight `identity<Int>(42)` is now a tokenizer spacing error; the dedicated `MOTH-RULE-0057`
  fixture uses spaced `identity < Int > (42)`. `just validate` passed. See the
  [triage record](./audits/closed_audits/AUD-0005-tokenizer-correctness.md#aud-0005-f01-tight--spacing-suppression-accepts-binary-comparisons-that-violate-the-operator-spacing-contract).

- AUD-0005-F03 was accepted and resolved by dispatching unsigned and signed numerics on
  `is_ascii_digit()` so Unicode Nd/Nl/No fall through to `invalid_character` (`MOTH-SYNTAX-0007`).
  Genuine `_` separator mistakes still use `MOTH-SYNTAX-0008`. `just validate` passed. See the
  [triage record](./audits/closed_audits/AUD-0005-tokenizer-correctness.md#aud-0005-f03-linked-diagnostics-lane-unicode-numeric-characters-are-diagnosed-as-_-separator-errors).

- AUD-0005-F02 was closed as superseded. TokenStream no longer tracks line and column; diagnostic
  positions come from byte spans plus `source::line_index`, which treats each bare CR as a line
  boundary. Empirical `moth check` of `a = 1\\n\\nzzzz` and `a = 1\\r\\rzzzz` both report
  `MOTH-RULE-0031` at `@page.moth:3:5`. See the [triage record](./audits/closed_audits/AUD-0005-tokenizer-correctness.md#aud-0005-f02-consecutive-bare-cr-newlines-are-consumed-as-horizontal-whitespace-drifting-line-and-column-tracking).

- AUD-0006-F06 was split: the missing authored-`start` valid-body fixture is accepted as part of
  F01 and now exists as the `entry_root_authored_start_function_success` case. The proposed rewrite of ~51 `compile_project_frontend` harness sites to
  `CompilerSymbolSet::preseeded_table` was rejected — those tests have no numeric `StringId`
  assertions, `tests/cases/` already runs production preseeding, and `compiler_symbols_tests`
  already pin the preseed prefix. See the [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f06-linked-tests-lane-no-rust-harness-test-drives-the-frontend-with-a-preseeded-string-table-and-the-only-authored-start-fixture-cannot-reach-f01).

- AUD-0006-F01 was accepted and resolved by rejecting ActiveModuleRoot authored `start` as
  `MOTH-RULE-0039` (`ReservedNameOwner::ImplicitStart`) in `validate_declared_name`, skipping
  `HeaderKind::StartFunction`, keeping helper-file `start` legal, and renaming
  `this_local_declaration_error` off `start` so it still reports exactly `MOTH-RULE-0040`.
  The unread `CompilerOwnedDeclaration.kind` field was deleted. The reservation is now
  superseded by the typed compiler-owned entry identity: the entry has no source name, so
  authored root `start` is an ordinary callable. See the
  [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f01-a-user-authored-root-level-start-function-reaches-the-compiler-invariant-lane-and-is-reported-as-a-compiler-bug).

- AUD-0006-F02 was accepted and resolved by aligning identifier naming predicates with Unicode
  letter case. `café` and `naïve_value` no longer warn `MOTH-RULE-0021`. See the
  [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f02-linked-diagnostics-lane-ascii-only-naming-predicates-warn-on-legal-unicode-identifiers-telling-the-user-to-use-the-convention-they-already-used).

- AUD-0006-F03 was accepted and resolved by deleting unused `StringIdRemap::has_non_identity_after`
  and the two tests that only pinned it. See the
  [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f03-linked-redundancy-lane-stringidremaphas_non_identity_after-has-no-production-caller-and-its-only-consumers-are-the-tests-that-pin-it).

- AUD-0006-F04 was accepted and resolved by importing the crate `StringTableResolver` in
  `path_interner/frozen.rs` and deleting the private duplicate. See the
  [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f04-linked-redundancy-lane-path_internerfrozenrs-defines-a-private-duplicate-of-the-crates-stringtableresolver-trait).

- AUD-0006-F05 was accepted and resolved by deleting unused `CompilerSymbolIds` /
  `PreseededStringTable` and returning `StringTable` from `preseeded_table`. See the
  [triage record](./audits/closed_audits/AUD-0006-frontend-symbols-correctness.md#aud-0006-f05-linked-redundancy-lane-the-typed-compilersymbolids-accessors-have-no-production-consumer).


- AUD-0002-F01 was accepted and resolved by batching provider-independent directory source
  read/tokenize work for sufficiently large owned-source sets while preserving serial reachability
  and provider resolution. The correction also remaps the mutable file-owned path-syntax table
  before header parsing and adds focused coverage for speculative tokenizer failures, deterministic
  order, exact-once reads and threshold behaviour. Full validation, benchmark checks and the
  required coordinator auditor pass returned clean. See the [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f01-directory-stage-0-discovery-and-preparation-is-fully-serial-while-every-parallel-and-caching-mechanism-is-reachable-only-from-the-single-file-synthetic-path).

- AUD-0002-F05 was accepted and resolved by scoping the synthetic scheduler and cache-loader
  comments to their reachable single-file paths and describing the directory batch with precise
  source-kind and serial-boundary terminology. The required full validation and coordinator auditor
  pass returned clean. See the [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f05-three-doc-comments-describe-parallel-and-cached-stage-0-behaviour-that-the-directory-path-cannot-reach).

- AUD-0002-F06 was accepted and implemented. `docs/roadmap/audit-log.md` now registers
  `build.stage0.discovery`, `build.stage0.preparation`, `build.stage0.graph`,
  `build.stage0.scheduling` and the `build.stage0` composite, and AUD-0002's Performance coverage is
  recorded as `P 2026-08 AUD-0002` against the first two. The compiler frontend and the proposed
  `contract.module_compilation_handoff` scope remain unregistered. See the
  [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f06-the-audit-scope-registry-has-no-entry-covering-stage-0-so-this-audit-can-record-no-freshness).

- AUD-0002-F02 was accepted and resolved by hoisting one immutable `StringTableForkSource` above
  the directory module loop. The coordinator validation and benchmark evidence passed, and the
  required auditor pass returned clean. See the [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f02-fork_for_module-is-called-per-module-inside-the-discovery-loop-copying-the-whole-string-table-once-per-module-against-its-own-api-guidance).

- AUD-0002-F03 was accepted and resolved by hoisting one `ModulePreparationContext` (and its owned
  `ProjectPathResolver`) above the directory module loop. The coordinator validation and benchmark
  evidence passed, and the required auditor pass returned clean. See the [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f03-projectpathresolver-is-deep-cloned-once-per-module-inside-the-discovery-loop).

- AUD-0002-F04 was accepted and resolved through the central timing and counter owners: directory
  read/tokenize now contributes to `frontend.prepare`, directory input facts are reported, and
  `StringTableBase::from_table` has stable counter coverage. Full validation and the required
  auditor pass returned clean. See the [triage record](./audits/closed_audits/AUD-0002-stage0-discovery-preparation-performance.md#aud-0002-f04-stage-0-directory-read--tokenize-is-unmeasured-and-the-counters-that-would-expose-it-read-zero-on-every-directory-build).

- AUD-0001-F01, AUD-0001-F02 and AUD-0001-F03 were corrected on branch `test-suite-honesty`. See each finding's triage record in [AUD-0001](./audits/closed_audits/AUD-0001-test-support-redundancy.md).
- AUD-0001-F04 was resolved in Phase 11 of the test-suite-honesty campaign, and its design gate turned out not to apply: the evidence recorded two `build_ast` implementations with different semantics, but there was one implementation reached through four names, so no consumer could have selected the wrong one. Corrected as a pure rename to `build_ast_with_registered_types`, `immutable_reference_expr` and `inferred_type_reference_expr`, with the bare forward deleted. See the resolution note in [AUD-0001](./audits/closed_audits/AUD-0001-test-support-redundancy.md#aud-0001-f04-sibling-fixture-supports-export-colliding-names-with-different-semantics).
- AUD-0001-F05 was resolved in the same phase: Phase 7 decided retire rather than adopt, and Phase 11 deleted `assert_diagnostic_reason` and `error_code_counts`. No token caller was added.

- AUD-0004-F01 and AUD-0004-F02 were accepted and resolved by simplifying the audit framework rather
  than by extending the registry. The scope registry is now a coverage ledger: an audit adds the row
  for the area it covers as part of its run, so there is no longer a registration step that can
  deadlock, and no scope taxonomy to satisfy before inspection. A `Never audited` section makes the
  unowned surface visible, which is the signal F01 showed the old two-table registry could not give.
  See the [report](./audits/closed_audits/AUD-0004-audit-scope-registry-coverage.md).
- AUD-0004-F03 was accepted and fixed. `tests.harness` now cites
  `src/compiler_frontend/tests/frontend_pipeline_tests.rs` at its real path.
