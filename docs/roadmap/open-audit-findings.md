# Open Audit Findings

Unresolved **formal audit** findings only. The evidence and triage decision live in each report under [open audits](./audits/open_audits/). Once every finding in a report is resolved, move the report to [closed audits](./audits/closed_audits/) and record its resolution in the [completed audits log](./completed_audits_log.md). New Correctness audits and incidental discoveries use [bug reports](../bug-reports.md), not this index.

- [Audit guide](./audit-guide.md)
- [Audit coverage log](./audit-log.md)
- [Audit-kind index](./audit-kinds/README.md)

## Audits in progress

None.

## Candidate findings

- [AUD-0029-F01: Three of the four value-use contexts and the return helper are all just `lower_expr`](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f01-three-of-the-four-value-use-contexts-and-the-return-helper-are-all-just-lower_expr)
  - `Redundancy` | `backends.js.lowering`
- [AUD-0029-F02: JS reserved-word escaping and two identifier fallbacks cannot fire](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f02-js-reserved-word-escaping-and-two-identifier-fallbacks-cannot-fire)
  - `Redundancy` | `backends.js.lowering`
- [AUD-0029-F03: Map-use and cast-policy demand scans each re-enumerate every statement and terminator operand](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f03-map-use-and-cast-policy-demand-scans-each-re-enumerate-every-statement-and-terminator-operand)
  - `Redundancy` | `backends.js.lowering`
- [AUD-0029-F04: Statement and Invoke paths each render the same fallible helper calls](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f04-statement-and-invoke-paths-each-render-the-same-fallible-helper-calls)
  - `Redundancy` | `backends.js.lowering`
- [AUD-0029-F05: Return terminators each rediscover the current function by linear scan](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f05-return-terminators-each-rediscover-the-current-function-by-linear-scan)
  - `Redundancy` | `backends.js.lowering`
- [AUD-0029-F06: `escape_js_char` duplicates the per-character loop of `escape_js_string`](./audits/open_audits/AUD-0029-js-lowering-redundancy.md#aud-0029-f06-escape_js_char-duplicates-the-per-character-loop-of-escape_js_string)
  - `Redundancy` | `backends.js.lowering`

- [AUD-0030-F01: Structured-lowering eligibility uses `InfrastructureFailure` as a shape signal and discards every error](./audits/open_audits/AUD-0030-js-lowering-style.md#aud-0030-f01-structured-lowering-eligibility-uses-infrastructurefailure-as-a-shape-signal-and-discards-every-error)
  - `Style` | `backends.js.lowering`
- [AUD-0030-F02: Fallible indented emission pairs `indent` by hand, and only the dispatcher unwinds it on error](./audits/open_audits/AUD-0030-js-lowering-style.md#aud-0030-f02-fallible-indented-emission-pairs-indent-by-hand-and-only-the-dispatcher-unwinds-it-on-error)
  - `Style` | `backends.js.lowering`
- [AUD-0030-F03: `lower_module` inlines the entry-invocation emitter and re-implements the checked function-name lookup](./audits/open_audits/AUD-0030-js-lowering-style.md#aud-0030-f03-lower_module-inlines-the-entry-invocation-emitter-and-re-implements-the-checked-function-name-lookup)
  - `Style` | `backends.js.lowering`
- [AUD-0030-F04: The fixed-collection capacity literal goes through a four-step conversion with three identical failure arms](./audits/open_audits/AUD-0030-js-lowering-style.md#aud-0030-f04-the-fixed-collection-capacity-literal-goes-through-a-four-step-conversion-with-three-identical-failure-arms)
  - `Style` | `backends.js.lowering`

- [AUD-0031-F01: Error location and trace helpers are emitted in every prelude but have no callers](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f01-error-location-and-trace-helpers-are-emitted-in-every-prelude-but-have-no-callers)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F02: Builtin error-carrier source is formatted in four places in the runtime](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f02-builtin-error-carrier-source-is-formatted-in-four-places-in-the-runtime)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F03: `NumericRuntimeHelperUsage::any` duplicates the per-field emission gates and already omits six fields](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f03-numericruntimehelperusageany-duplicates-the-per-field-emission-gates-and-already-omits-six-fields)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F04: Dec cast helper emission re-derives `JsNumericConversion::required_helpers`](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f04-dec-cast-helper-emission-re-derives-jsnumericconversionrequired_helpers)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F05: Core package helper emission repeats `emit_referenced_core_helpers` and keeps a parallel `TimeJsHelper` type](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f05-core-package-helper-emission-repeats-emit_referenced_core_helpers-and-keeps-a-parallel-timejshelper-type)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F06: Parse-failure message construction is repeated across three cast helpers](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f06-parse-failure-message-construction-is-repeated-across-three-cast-helpers)
  - `Redundancy` | `backends.js.runtime`
- [AUD-0031-F07: Collection and map helper templates keep constant interpolation slots from removed carrier variants](./audits/open_audits/AUD-0031-js-runtime-redundancy.md#aud-0031-f07-collection-and-map-helper-templates-keep-constant-interpolation-slots-from-removed-carrier-variants)
  - `Redundancy` | `backends.js.runtime`

- [AUD-0032-F01: The runtime module map misplaces the choice group and misstates which helpers set top-level constants](./audits/open_audits/AUD-0032-js-runtime-comments.md#aud-0032-f01-the-runtime-module-map-misplaces-the-choice-group-and-misstates-which-helpers-set-top-level-constants)
  - `Comments` | `backends.js.runtime`
- [AUD-0032-F02: Error-helper comments describe propagation-context helpers that no path uses](./audits/open_audits/AUD-0032-js-runtime-comments.md#aud-0032-f02-error-helper-comments-describe-propagation-context-helpers-that-no-path-uses)
  - `Comments` | `backends.js.runtime`
- [AUD-0032-F03: The string-helper header claims general `String` ownership for a console-only formatter](./audits/open_audits/AUD-0032-js-runtime-comments.md#aud-0032-f03-the-string-helper-header-claims-general-string-ownership-for-a-console-only-formatter)
  - `Comments` | `backends.js.runtime`
- [AUD-0032-F04: The fast integer wrap comment refers to a multiply helper that does not exist](./audits/open_audits/AUD-0032-js-runtime-comments.md#aud-0032-f04-the-fast-integer-wrap-comment-refers-to-a-multiply-helper-that-does-not-exist)
  - `Comments` | `backends.js.runtime`
- [AUD-0032-F05: Binary-float negation comment narrates its refactor history](./audits/open_audits/AUD-0032-js-runtime-comments.md#aud-0032-f05-binary-float-negation-comment-narrates-its-refactor-history)
  - `Comments` | `backends.js.runtime`

- [AUD-0033-F01: Payload-free variant lowering is dead after the Wasm shape gate](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f01-payload-free-variant-lowering-is-dead-after-the-wasm-shape-gate)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F02: Jump-argument transfer re-validates HIR jump-edge invariants](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f02-jump-argument-transfer-re-validates-hir-jump-edge-invariants)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F03: External host-call lowering is an always-failing stub path](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f03-external-host-call-lowering-is-an-always-failing-stub-path)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F04: Result-local resolution and carrier checks are repeated across statement lowering](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f04-result-local-resolution-and-carrier-checks-are-repeated-across-statement-lowering)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F05: Binary-float precision-to-carrier mapping is restated per call site](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f05-binary-float-precision-to-carrier-mapping-is-restated-per-call-site)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F06: Function lowering context keeps parallel copies of block and local facts](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f06-function-lowering-context-keeps-parallel-copies-of-block-and-local-facts)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F07: The expression move hint has no consumer](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f07-the-expression-move-hint-has-no-consumer)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F08: HIR block and local-type lookups are reimplemented and repeated](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f08-hir-block-and-local-type-lookups-are-reimplemented-and-repeated)
  - `Redundancy` | `backends.wasm.hir_to_lir`
- [AUD-0033-F09: The empty String collection capability predicate is restated in lowering](./audits/open_audits/AUD-0033-wasm-hir-to-lir-redundancy.md#aud-0033-f09-the-empty-string-collection-capability-predicate-is-restated-in-lowering)
  - `Redundancy` | `backends.wasm.hir_to_lir`

- [AUD-0034-F01: `lower_binary_expression` duplicates the equality arms and re-matches operators it already split](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f01-lower_binary_expression-duplicates-the-equality-arms-and-re-matches-operators-it-already-split)
  - `Style` | `backends.wasm.hir_to_lir`
- [AUD-0034-F02: `lower_expression` is one long match with an inline literal decoder](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f02-lower_expression-is-one-long-match-with-an-inline-literal-decoder)
  - `Style` | `backends.wasm.hir_to_lir`
- [AUD-0034-F03: Export wrapper synthesis is one long loop body with a hand-rolled local allocator](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f03-export-wrapper-synthesis-is-one-long-loop-body-with-a-hand-rolled-local-allocator)
  - `Style` | `backends.wasm.hir_to_lir`
- [AUD-0034-F04: HIR records are cloned to work around borrows the HIR lifetime already avoids](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f04-hir-records-are-cloned-to-work-around-borrows-the-hir-lifetime-already-avoids)
  - `Style` | `backends.wasm.hir_to_lir`
- [AUD-0034-F05: Range-candidate lowering replaces named HIR fields with positional arrays](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f05-range-candidate-lowering-replaces-named-hir-fields-with-positional-arrays)
  - `Style` | `backends.wasm.hir_to_lir`
- [AUD-0034-F06: Long paths are spelled inline instead of imported](./audits/open_audits/AUD-0034-wasm-hir-to-lir-style.md#aud-0034-f06-long-paths-are-spelled-inline-instead-of-imported)
  - `Style` | `backends.wasm.hir_to_lir`

- [AUD-0035-F01: Backend debug flags and outputs have no production producer and no reader](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f01-backend-debug-flags-and-outputs-have-no-production-producer-and-no-reader)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F02: `WasmTargetFeatures` carries five flags with no supported true value](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f02-wasmtargetfeatures-carries-five-flags-with-no-supported-true-value)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F03: Runtime string helpers duplicate append, decimal-digit and header-layout emission](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f03-runtime-string-helpers-duplicate-append-decimal-digit-and-header-layout-emission)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F05: Reserved LIR variants and local roles have no producer](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f05-reserved-lir-variants-and-local-roles-have-no-producer)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F06: `WasmMemoryPlan` and `HeapBaseStrategy` are constant configuration](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f06-wasmmemoryplan-and-heapbasestrategy-are-constant-configuration)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F07: Helper function-index resolution is implemented four ways](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f07-helper-function-index-resolution-is-implemented-four-ways)
  - `Redundancy` | `backends.wasm.lir_emission`
- [AUD-0035-F08: The LIR `Copy`/`Move` distinction has no consumer](./audits/open_audits/AUD-0035-wasm-lir-emission-redundancy.md#aud-0035-f08-the-lir-copymove-distinction-has-no-consumer)
  - `Redundancy` | `backends.wasm.lir_emission`

- [AUD-0036-F01: Request, result and emit docs describe consumers and gating that do not exist](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f01-request-result-and-emit-docs-describe-consumers-and-gating-that-do-not-exist)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F02: Dead-code allowances name clients that do not exist or no owner at all](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f02-dead-code-allowances-name-clients-that-do-not-exist-or-no-owner-at-all)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F03: `WasmAbiType::Void` is documented as the unit-return marker, which is no longer true](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f03-wasmabitypevoid-is-documented-as-the-unit-return-marker-which-is-no-longer-true)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F04: Runtime helper docs use a stale drop-site term and misstate the live release export](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f04-runtime-helper-docs-use-a-stale-drop-site-term-and-misstate-the-live-release-export)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F05: Why LIR has three comparison families is not documented](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f05-why-lir-has-three-comparison-families-is-not-documented)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F06: `StringFromFloat` does not point to the canonical float-formatting contract it must match](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f06-stringfromfloat-does-not-point-to-the-canonical-float-formatting-contract-it-must-match)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F07: `support.rs` cites a decision label, "D5", that no current document defines](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f07-supportrs-cites-a-decision-label-d5-that-no-current-document-defines)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F08: `emit/mod.rs` does not map the emission pipeline or the runtime-helper files](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f08-emitmodrs-does-not-map-the-emission-pipeline-or-the-runtime-helper-files)
  - `Comments` | `backends.wasm.lir_emission`
- [AUD-0036-F09: Narration, duplicated comments and one misleading stage phrase in the orchestration layer](./audits/open_audits/AUD-0036-wasm-lir-emission-comments.md#aud-0036-f09-narration-duplicated-comments-and-one-misleading-stage-phrase-in-the-orchestration-layer)
  - `Comments` | `backends.wasm.lir_emission`

- [AUD-0037-F01: Resource emission re-checks destination conflicts the resource plan already rejected](./audits/open_audits/AUD-0037-html-project-builder-redundancy.md#aud-0037-f01-resource-emission-re-checks-destination-conflicts-the-resource-plan-already-rejected)
  - `Redundancy` | `projects.html_project.builder`
- [AUD-0037-F02: Per-entry compile records re-package `ProjectEntry` and `Module` facts three times](./audits/open_audits/AUD-0037-html-project-builder-redundancy.md#aud-0037-f02-per-entry-compile-records-re-package-projectentry-and-module-facts-three-times)
  - `Redundancy` | `projects.html_project.builder`
- [AUD-0037-F03: `HtmlRouteOutputPlan` stores an impossible JS-only state and is derived twice per Wasm entry](./audits/open_audits/AUD-0037-html-project-builder-redundancy.md#aud-0037-f03-htmlrouteoutputplan-stores-an-impossible-js-only-state-and-is-derived-twice-per-wasm-entry)
  - `Redundancy` | `projects.html_project.builder`
- [AUD-0037-F04: The Wasm result adapter exists only to drop a dead `debug` field](./audits/open_audits/AUD-0037-html-project-builder-redundancy.md#aud-0037-f04-the-wasm-result-adapter-exists-only-to-drop-a-dead-debug-field)
  - `Redundancy` | `projects.html_project.builder`
- [AUD-0037-F05: HTML root-slot names are listed independently at registration and interpretation](./audits/open_audits/AUD-0037-html-project-builder-redundancy.md#aud-0037-f05-html-root-slot-names-are-listed-independently-at-registration-and-interpretation)
  - `Redundancy` | `projects.html_project.builder`

- [AUD-0038-F01: `compile_one_module` repeats one validate-and-capture block four times](./audits/open_audits/AUD-0038-html-project-builder-style.md#aud-0038-f01-compile_one_module-repeats-one-validate-and-capture-block-four-times)
  - `Style` | `projects.html_project.builder`
- [AUD-0038-F02: `build_backend` is a 256-line function that interleaves six phases](./audits/open_audits/AUD-0038-html-project-builder-style.md#aud-0038-f02-build_backend-is-a-256-line-function-that-interleaves-six-phases)
  - `Style` | `projects.html_project.builder`
- [AUD-0038-F03: `HtmlJsCompileInput` spells long type paths inline, including an already imported `HashMap`](./audits/open_audits/AUD-0038-html-project-builder-style.md#aud-0038-f03-htmljscompileinput-spells-long-type-paths-inline-including-an-already-imported-hashmap)
  - `Style` | `projects.html_project.builder`
- [AUD-0038-F04: HTML diagnostic capture helpers make most callers spell unused arguments](./audits/open_audits/AUD-0038-html-project-builder-style.md#aud-0038-f04-html-diagnostic-capture-helpers-make-most-callers-spell-unused-arguments)
  - `Style` | `projects.html_project.builder`
- [AUD-0038-F05: `parse_required_string` is misnamed and steered by a positional boolean](./audits/open_audits/AUD-0038-html-project-builder-style.md#aud-0038-f05-parse_required_string-is-misnamed-and-steered-by-a-positional-boolean)
  - `Style` | `projects.html_project.builder`

- [AUD-0039-F01: Build state keeps a test-only diagnostics summary computed on every build](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f01-build-state-keeps-a-test-only-diagnostics-summary-computed-on-every-build)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F02: The watcher reimplements the source-discovery hidden-directory rule twice](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f02-the-watcher-reimplements-the-source-discovery-hidden-directory-rule-twice)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F03: Dev error pages keep a private copy of the frontend HTML text escaper](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f03-dev-error-pages-keep-a-private-copy-of-the-frontend-html-text-escaper)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F04: Published HTML entries are revalidated against the live filesystem after snapshot capture](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f04-published-html-entries-are-revalidated-against-the-live-filesystem-after-snapshot-capture)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F05: Runtime-report protocol limits and titles are maintained separately in Rust and the injected client](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f05-runtime-report-protocol-limits-and-titles-are-maintained-separately-in-rust-and-the-injected-client)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F06: Static request handling carries duplicated and unreachable branches](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f06-static-request-handling-carries-duplicated-and-unreachable-branches)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F07: Initial-build and rebuild cycle reporting are duplicated](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f07-initial-build-and-rebuild-cycle-reporting-are-duplicated)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F08: `served_artifacts_version` mirrors `last_build_version` at its only production read](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f08-served_artifacts_version-mirrors-last_build_version-at-its-only-production-read)
  - `Redundancy` | `projects.dev_server`
- [AUD-0039-F09: Dev host path and failure helpers are duplicated or only forward](./audits/open_audits/AUD-0039-dev-server-redundancy.md#aud-0039-f09-dev-host-path-and-failure-helpers-are-duplicated-or-only-forward)
  - `Redundancy` | `projects.dev_server`

- [AUD-0040-F01: The hidden-directory predicate's doc comment describes behaviour the code does not have](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f01-the-hidden-directory-predicates-doc-comment-describes-behaviour-the-code-does-not-have)
  - `Comments` | `projects.dev_server`
- [AUD-0040-F02: The module map omits `static_files`, misplaces report deduplication and does not state the publication flow](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f02-the-module-map-omits-static_files-misplaces-report-deduplication-and-does-not-state-the-publication-flow)
  - `Comments` | `projects.dev_server`
- [AUD-0040-F03: Build publication relies on a single publisher, which no comment states](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f03-build-publication-relies-on-a-single-publisher-which-no-comment-states)
  - `Comments` | `projects.dev_server`
- [AUD-0040-F04: The routing doc sits on a test-only wrapper, leaving the production resolver's existence contract undocumented](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f04-the-routing-doc-sits-on-a-test-only-wrapper-leaving-the-production-resolvers-existence-contract-undocumented)
  - `Comments` | `projects.dev_server`
- [AUD-0040-F05: `BuildState` does not explain its latest-attempt and last-known-good split](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f05-buildstate-does-not-explain-its-latest-attempt-and-last-known-good-split)
  - `Comments` | `projects.dev_server`
- [AUD-0040-F06: The rebuild limit comment names the wrong mechanism and omits that changes made during a pause are absorbed](./audits/open_audits/AUD-0040-dev-server-comments.md#aud-0040-f06-the-rebuild-limit-comment-names-the-wrong-mechanism-and-omits-that-changes-made-during-a-pause-are-absorbed)
  - `Comments` | `projects.dev_server`

- [AUD-0041-F01: Entry assembly re-implements the facade cross-module reachability walk](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f01-entry-assembly-re-implements-the-facade-cross-module-reachability-walk)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F02: Config bootstrap failures are finalised by two paths with divergent policies](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f02-config-bootstrap-failures-are-finalised-by-two-paths-with-divergent-policies)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F03: The no-config defaults path duplicates the authored-config section policy](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f03-the-no-config-defaults-path-duplicates-the-authored-config-section-policy)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F04: Retired flat-key and `entry_root` migration rejections persist as special cases](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f04-retired-flat-key-and-entry_root-migration-rejections-persist-as-special-cases)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F05: `BuildResult::finish_output` repeats `finalize_backend_failure`](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f05-buildresultfinish_output-repeats-finalize_backend_failure)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F06: Thin twins and forwarders in config value validation](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f06-thin-twins-and-forwarders-in-config-value-validation)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F07: Execution owner maps are discarded after assembly and rebuilt for native requirements](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f07-execution-owner-maps-are-discarded-after-assembly-and-rebuilt-for-native-requirements)
  - `Redundancy` | `build.project_config`
- [AUD-0041-F08: Empty entry-path defaulting is copied at three `check_if_valid_path` callers](./audits/open_audits/AUD-0041-build-project-config-redundancy.md#aud-0041-f08-empty-entry-path-defaulting-is-copied-at-three-check_if_valid_path-callers)
  - `Redundancy` | `build.project_config`

- [AUD-0042-F01: `build.rs` combines link assembly with command orchestration in one 2351-line file](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f01-buildrs-combines-link-assembly-with-command-orchestration-in-one-2351-line-file)
  - `Style` | `build.project_config`
- [AUD-0042-F02: `from_successful_boundaries` hides symbol naming and entry assembly in one ~300-line body with a mutating closure](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f02-from_successful_boundaries-hides-symbol-naming-and-entry-assembly-in-one-300-line-body-with-a-mutating-closure)
  - `Style` | `build.project_config`
- [AUD-0042-F03: The project facade plan is a misnamed four-tuple alias](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f03-the-project-facade-plan-is-a-misnamed-four-tuple-alias)
  - `Style` | `build.project_config`
- [AUD-0042-F04: One module-ref invariant is enforced through three failure lanes](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f04-one-module-ref-invariant-is-enforced-through-three-failure-lanes)
  - `Style` | `build.project_config`
- [AUD-0042-F05: `build_project` writes its `discovery_stops` out-parameter at every return, and one return misses it](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f05-build_project-writes-its-discovery_stops-out-parameter-at-every-return-and-one-return-misses-it)
  - `Style` | `build.project_config`
- [AUD-0042-F06: Top-level `build_system` layout: an output-owned `utils.rs` and a `mod.rs` without a map](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f06-top-level-build_system-layout-an-output-owned-utilsrs-and-a-modrs-without-a-map)
  - `Style` | `build.project_config`
- [AUD-0042-F07: `load_project_config` re-tests `entry_dir.is_dir()` after its single-file guard](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f07-load_project_config-re-tests-entry_diris_dir-after-its-single-file-guard)
  - `Style` | `build.project_config`
- [AUD-0042-F08: Generated-name map types and imported names are spelled with long qualified paths](./audits/open_audits/AUD-0042-build-project-config-style.md#aud-0042-f08-generated-name-map-types-and-imported-names-are-spelled-with-long-qualified-paths)
  - `Style` | `build.project_config`

- [AUD-0043-F01: Structure-diagnostic capture is re-implemented eight times in `source_tree_index.rs`, with two builders for one diagnostic](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f01-structure-diagnostic-capture-is-re-implemented-eight-times-in-source_tree_indexrs-with-two-builders-for-one-diagnostic)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F02: The synthetic traversal keeps policy, outcome and result layers that each have one live shape](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f02-the-synthetic-traversal-keeps-policy-outcome-and-result-layers-that-each-have-one-live-shape)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F03: `finalize_failed_discovery` re-implements `into_failure` and `discovery_finalization_error` and guards one invariant twice with opposite lanes](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f03-finalize_failed_discovery-re-implements-into_failure-and-discovery_finalization_error-and-guards-one-invariant-twice-with-opposite-lanes)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F04: Two identical synthetic scan wrappers deep-clone `ProjectPathResolver` per file to satisfy an `&Option` parameter](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f04-two-identical-synthetic-scan-wrappers-deep-clone-projectpathresolver-per-file-to-satisfy-an-option-parameter)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F05: `SourceTreeIndex` retains two production fields that only `#[cfg(test)]` accessors read](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f05-sourcetreeindex-retains-two-production-fields-that-only-cfgtest-accessors-read)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F06: The missing-source loader duplicates its per-file read closure and re-sorts already ordered results](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f06-the-missing-source-loader-duplicates-its-per-file-read-closure-and-re-sorts-already-ordered-results)
  - `Redundancy` | `build.stage0.discovery`
- [AUD-0043-F07: `ClassifiedSource` and `SourceInventory` mirror `SourceRecord` and `SourceTreeIndex` field for field](./audits/open_audits/AUD-0043-stage0-discovery-redundancy.md#aud-0043-f07-classifiedsource-and-sourceinventory-mirror-sourcerecord-and-sourcetreeindex-field-for-field)
  - `Redundancy` | `build.stage0.discovery`

- [AUD-0044-F01: Source-ownership comments say only normal or support roots own sources, but entry-only modules own them too](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f01-source-ownership-comments-say-only-normal-or-support-roots-own-sources-but-entry-only-modules-own-them-too)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F02: The parallel missing-source threshold comments describe project and module workloads that only the synthetic single-file lane reaches](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f02-the-parallel-missing-source-threshold-comments-describe-project-and-module-workloads-that-only-the-synthetic-single-file-lane-reaches)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F03: `SourcePackageBoundaryIndexes` says each `SourceTreeIndex` owns dense `SourceId`s, which the index explicitly does not](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f03-sourcepackageboundaryindexes-says-each-sourcetreeindex-owns-dense-sourceids-which-the-index-explicitly-does-not)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F04: The discovery module map omits seven child files and still calls `source_loading` "raw file I/O"](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f04-the-discovery-module-map-omits-seven-child-files-and-still-calls-source_loading-raw-file-io)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F05: Synthetic traversal comments describe a configurable "policy" and a "shared BFS" that no longer exist](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f05-synthetic-traversal-comments-describe-a-configurable-policy-and-a-shared-bfs-that-no-longer-exist)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F06: Two doc comments describe the wrong item](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f06-two-doc-comments-describe-the-wrong-item)
  - `Comments` | `build.stage0.discovery`
- [AUD-0044-F07: The `source_discovery_error` header lists two failure lanes, omitting producer-captured `Premerge` failures](./audits/open_audits/AUD-0044-stage0-discovery-comments.md#aud-0044-f07-the-source_discovery_error-header-lists-two-failure-lanes-omitting-producer-captured-premerge-failures)
  - `Comments` | `build.stage0.discovery`

- [AUD-0045-F01: `diagnostic_family!` duplicates its whole row and view expansion per constructor arm](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f01-diagnostic_family-duplicates-its-whole-row-and-view-expansion-per-constructor-arm)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F02: Label message roles are kept in hand-numbered parallel tables](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f02-label-message-roles-are-kept-in-hand-numbered-parallel-tables)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F03: Root-domain failure capture is rebuilt at six call sites, four with an unreachable error branch](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f03-root-domain-failure-capture-is-rebuilt-at-six-call-sites-four-with-an-unreachable-error-branch)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F04: Primary-label handling duplicates every secondary-label walk](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f04-primary-label-handling-duplicates-every-secondary-label-walk)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F05: `StoredPlace` mirrors `DiagnosticPlace` and every reader converts it back](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f05-storedplace-mirrors-diagnosticplace-and-every-reader-converts-it-back)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F06: Two private forwarders add a navigation step without a boundary](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f06-two-private-forwarders-add-a-navigation-step-without-a-boundary)
  - `Redundancy` | `frontend.compiler_messages.core`
- [AUD-0045-F07: Report memory metrics restate every store metric field by field](./audits/open_audits/AUD-0045-compiler-messages-core-redundancy.md#aud-0045-f07-report-memory-metrics-restate-every-store-metric-field-by-field)
  - `Redundancy` | `frontend.compiler_messages.core`

- [AUD-0046-F01: Long fully qualified paths in signatures whose types are already imported](./audits/open_audits/AUD-0046-compiler-messages-core-style.md#aud-0046-f01-long-fully-qualified-paths-in-signatures-whose-types-are-already-imported)
  - `Style` | `frontend.compiler_messages.core`
- [AUD-0046-F02: Path-table pairing check lives in the infrastructure-failure module, away from its only caller](./audits/open_audits/AUD-0046-compiler-messages-core-style.md#aud-0046-f02-path-table-pairing-check-lives-in-the-infrastructure-failure-module-away-from-its-only-caller)
  - `Style` | `frontend.compiler_messages.core`
- [AUD-0046-F03: `draft.rs` carries an in-file test module](./audits/open_audits/AUD-0046-compiler-messages-core-style.md#aud-0046-f03-draftrs-carries-an-in-file-test-module)
  - `Style` | `frontend.compiler_messages.core`
- [AUD-0046-F06: `CompilerStage` lint suppression gives the wrong reason and is broader than needed](./audits/open_audits/AUD-0046-compiler-messages-core-style.md#aud-0046-f06-compilerstage-lint-suppression-gives-the-wrong-reason-and-is-broader-than-needed)
  - `Style` | `frontend.compiler_messages.core`

- [AUD-0047-F01: Fallible-handling prose has two owners, and seven arms of the second are unreachable](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f01-fallible-handling-prose-has-two-owners-and-seven-arms-of-the-second-are-unreachable)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F02: Terminal and dev-server views each implement the same label line, source frame and severity presentation](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f02-terminal-and-dev-server-views-each-implement-the-same-label-line-source-frame-and-severity-presentation)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F03: One-based coordinate conversion is repeated at six sites through two identical helpers](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f03-one-based-coordinate-conversion-is-repeated-at-six-sites-through-two-identical-helpers)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F04: The dev-server diagnostic renderer keeps a private copy of the frontend HTML escaper](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f04-the-dev-server-diagnostic-renderer-keeps-a-private-copy-of-the-frontend-html-escaper)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F05: Code-to-reason round trips leave message helpers with unreachable arms, one of them for an unproduced reason](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f05-code-to-reason-round-trips-leave-message-helpers-with-unreachable-arms-one-of-them-for-an-unproduced-reason)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F06: Most family renderers only forward to a single-caller `*_message` helper](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f06-most-family-renderers-only-forward-to-a-single-caller-_message-helper)
  - `Redundancy` | `frontend.compiler_messages.render`
- [AUD-0047-F07: The direct-special-file message re-derives the config file name from rendered path text](./audits/open_audits/AUD-0047-diagnostic-render-redundancy.md#aud-0047-f07-the-direct-special-file-message-re-derives-the-config-file-name-from-rendered-path-text)
  - `Redundancy` | `frontend.compiler_messages.render`

- [AUD-0048-F01: Render entry-point headers misstate where prose lives and give no module map](./audits/open_audits/AUD-0048-diagnostic-render-comments.md#aud-0048-f01-render-entry-point-headers-misstate-where-prose-lives-and-give-no-module-map)
  - `Comments` | `frontend.compiler_messages.render`
- [AUD-0048-F02: Four doc comments state facts the code contradicts](./audits/open_audits/AUD-0048-diagnostic-render-comments.md#aud-0048-f02-four-doc-comments-state-facts-the-code-contradicts)
  - `Comments` | `frontend.compiler_messages.render`
- [AUD-0048-F03: Boilerplate WHAT/WHY doc comments on forwarding renderers restate the call they make](./audits/open_audits/AUD-0048-diagnostic-render-comments.md#aud-0048-f03-boilerplate-whatwhy-doc-comments-on-forwarding-renderers-restate-the-call-they-make)
  - `Comments` | `frontend.compiler_messages.render`

- [AUD-0049-F01: Logical-row derivation allocates a sort key and fallback root that most registration lanes discard](./audits/open_audits/AUD-0049-source-database-performance.md#aud-0049-f01-logical-row-derivation-allocates-a-sort-key-and-fallback-root-that-most-registration-lanes-discard)
  - `Performance` | `frontend.source_database`

- [AUD-0050-F01: Two doc comments are attached to the wrong items](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f01-two-doc-comments-are-attached-to-the-wrong-items)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F02: `SourceId` docs call its slot index a "source-record" index](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f02-sourceid-docs-call-its-slot-index-a-source-record-index)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F03: Frozen-identity docs name the test-only `from_parts` as the production root freeze](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f03-frozen-identity-docs-name-the-test-only-from_parts-as-the-production-root-freeze)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F04: `source/mod.rs` omits two submodules and contradicts `line_index` ownership](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f04-sourcemodrs-omits-two-submodules-and-contradicts-line_index-ownership)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F05: The cold load-failure rationale states a stale payload width](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f05-the-cold-load-failure-rationale-states-a-stale-payload-width)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F06: Span docs present resolver qualification as the global-span contract, but only test code qualifies resolvers](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f06-span-docs-present-resolver-qualification-as-the-global-span-contract-but-only-test-code-qualifies-resolvers)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F07: `LineIndex` doc cites an undefined "1C1 table shape"](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f07-lineindex-doc-cites-an-undefined-1c1-table-shape)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F08: `logical_path_in_fork` doc opens with an ungrammatical sentence](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f08-logical_path_in_fork-doc-opens-with-an-ungrammatical-sentence)
  - `Comments` | `frontend.source_database`
- [AUD-0050-F09: Dense-index `expect` calls state their assumption without the bound that proves it](./audits/open_audits/AUD-0050-source-database-comments.md#aud-0050-f09-dense-index-expect-calls-state-their-assumption-without-the-bound-that-proves-it)
  - `Comments` | `frontend.source_database`

- [AUD-0051-F01: File-relative dependency resolution survives although every dependency path rejects `.` and `..` before Stage 0](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f01-file-relative-dependency-resolution-survives-although-every-dependency-path-rejects--and--before-stage-0)
  - `Redundancy` | `frontend.paths`
- [AUD-0051-F02: The `..` dependency rule is re-checked after header validation, including a byte-identical helper copy](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f02-the--dependency-rule-is-re-checked-after-header-validation-including-a-byte-identical-helper-copy)
  - `Redundancy` | `frontend.paths`
- [AUD-0051-F03: The hidden source-directory rule has a named owner but is inlined at four build sites](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f03-the-hidden-source-directory-rule-has-a-named-owner-but-is-inlined-at-four-build-sites)
  - `Redundancy` | `frontend.paths`
- [AUD-0051-F04: `resolve_dependency_as_compile_time_path` exposes a base kind that only tests read](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f04-resolve_dependency_as_compile_time_path-exposes-a-base-kind-that-only-tests-read)
  - `Redundancy` | `frontend.paths`
- [AUD-0051-F05: The explicit-extension rule for path components is implemented twice inside the area](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f05-the-explicit-extension-rule-for-path-components-is-implemented-twice-inside-the-area)
  - `Redundancy` | `frontend.paths`
- [AUD-0051-F06: `ResolvedFileReferenceTable::validate` re-proves map invariants that only `push` can establish](./audits/open_audits/AUD-0051-frontend-paths-redundancy.md#aud-0051-f06-resolvedfilereferencetablevalidate-re-proves-map-invariants-that-only-push-can-establish)
  - `Redundancy` | `frontend.paths`

- [AUD-0052-F01: Dependency-resolution names carry the file-value "compile-time path" vocabulary and retired alternatives](./audits/open_audits/AUD-0052-frontend-paths-style.md#aud-0052-f01-dependency-resolution-names-carry-the-file-value-compile-time-path-vocabulary-and-retired-alternatives)
  - `Style` | `frontend.paths`
- [AUD-0052-F02: The `paths` module map is incomplete, and `path_normalization.rs` mixes four unrelated responsibilities](./audits/open_audits/AUD-0052-frontend-paths-style.md#aud-0052-f02-the-paths-module-map-is-incomplete-and-path_normalizationrs-mixes-four-unrelated-responsibilities)
  - `Style` | `frontend.paths`
- [AUD-0052-F03: Dependency validation has a pass-through split, unused parameters and repeated base canonicalisation](./audits/open_audits/AUD-0052-frontend-paths-style.md#aud-0052-f03-dependency-validation-has-a-pass-through-split-unused-parameters-and-repeated-base-canonicalisation)
  - `Style` | `frontend.paths`

- [AUD-0053-F01: The two compiler services duplicate the whole prepared-input setup](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f01-the-two-compiler-services-duplicate-the-whole-prepared-input-setup)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F02: Request canonicalisation re-derives its projection inputs instead of reusing their owners](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f02-request-canonicalisation-re-derives-its-projection-inputs-instead-of-reusing-their-owners)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F03: The function-origin merge repeats a cross-surface conflict check that cannot fail](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f03-the-function-origin-merge-repeats-a-cross-surface-conflict-check-that-cannot-fail)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F04: The generated transaction repeats one completed-record lookup and one completion check several times](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f04-the-generated-transaction-repeats-one-completed-record-lookup-and-one-completion-check-several-times)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F05: Generated request driving duplicates its fact projection, its driver loop and its materialisation input](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f05-generated-request-driving-duplicates-its-fact-projection-its-driver-loop-and-its-materialisation-input)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F06: Constraint convergence builds base and sidecar nodes and private targets through parallel copies](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f06-constraint-convergence-builds-base-and-sidecar-nodes-and-private-targets-through-parallel-copies)
  - `Redundancy` | `frontend.module_compilation`
- [AUD-0053-F07: Thin forwarders and re-derived values remain around the service's stage calls](./audits/open_audits/AUD-0053-module-compilation-redundancy.md#aud-0053-f07-thin-forwarders-and-re-derived-values-remain-around-the-services-stage-calls)
  - `Redundancy` | `frontend.module_compilation`

- [AUD-0054-F01: `run_semantic_stages` is a 770-line function with stale step landmarks](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f01-run_semantic_stages-is-a-770-line-function-with-stale-step-landmarks)
  - `Style` | `frontend.module_compilation`
- [AUD-0054-F02: Long crate paths are spelled inline although the module already imports them](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f02-long-crate-paths-are-spelled-inline-although-the-module-already-imports-them)
  - `Style` | `frontend.module_compilation`
- [AUD-0054-F03: Read-only constraint phases borrow the generated transaction mutably](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f03-read-only-constraint-phases-borrow-the-generated-transaction-mutably)
  - `Style` | `frontend.module_compilation`
- [AUD-0054-F04: Constraint convergence keeps a 285-line test module inside the production file](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f04-constraint-convergence-keeps-a-285-line-test-module-inside-the-production-file)
  - `Style` | `frontend.module_compilation`
- [AUD-0054-F05: Source path rendering hides a panic inside a fallible-looking iterator chain](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f05-source-path-rendering-hides-a-panic-inside-a-fallible-looking-iterator-chain)
  - `Style` | `frontend.module_compilation`
- [AUD-0054-F06: The preparation anchor path is cloned only to be reborrowed](./audits/open_audits/AUD-0054-module-compilation-style.md#aud-0054-f06-the-preparation-anchor-path-is-cloned-only-to-be-reborrowed)
  - `Style` | `frontend.module_compilation`

- [AUD-0055-F01: Concrete-summary eligibility and callable-origin shape rules are encoded three times](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f01-concrete-summary-eligibility-and-callable-origin-shape-rules-are-encoded-three-times)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F02: Two independent walks enumerate every canonical identity of a declaration record](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f02-two-independent-walks-enumerate-every-canonical-identity-of-a-declaration-record)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F03: The root-to-binding join runs three times per draft build](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f03-the-root-to-binding-join-runs-three-times-per-draft-build)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F04: Callable signature projection is duplicated between free functions and receiver methods](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f04-callable-signature-projection-is-duplicated-between-free-functions-and-receiver-methods)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F05: Header-to-origin projection is repeated across export projection helpers](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f05-header-to-origin-projection-is-repeated-across-export-projection-helpers)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F06: Closure repeats provider-row resolution seven times and keeps a dead provider dedup](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f06-closure-repeats-provider-row-resolution-seven-times-and-keeps-a-dead-provider-dedup)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F07: Trait projection keeps an unreachable public-name fallback and rebuilds the nominal resolver per binding](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f07-trait-projection-keeps-an-unreachable-public-name-fallback-and-rebuilds-the-nominal-resolver-per-binding)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F08: `PublicEvidenceOwnership` is a single-variant field never read in production](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f08-publicevidenceownership-is-a-single-variant-field-never-read-in-production)
  - `Redundancy` | `frontend.public_interface`
- [AUD-0055-F09: Interface validation duplicates its declaration index and external-type check locally](./audits/open_audits/AUD-0055-public-interface-redundancy.md#aud-0055-f09-interface-validation-duplicates-its-declaration-index-and-external-type-check-locally)
  - `Redundancy` | `frontend.public_interface`

- [AUD-0056-F01: Eight comments are truncated or unterminated, including a correctness argument](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f01-eight-comments-are-truncated-or-unterminated-including-a-correctness-argument)
  - `Comments` | `frontend.public_interface`
- [AUD-0056-F02: The origin-sorted ordering that interface lookups rely on is undocumented, and two comments contradict it](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f02-the-origin-sorted-ordering-that-interface-lookups-rely-on-is-undocumented-and-two-comments-contradict-it)
  - `Comments` | `frontend.public_interface`
- [AUD-0056-F03: Stale migration history and a non-existent plan reference](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f03-stale-migration-history-and-a-non-existent-plan-reference)
  - `Comments` | `frontend.public_interface`
- [AUD-0056-F04: Module and closure documentation describes structures and scenarios that do not exist](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f04-module-and-closure-documentation-describes-structures-and-scenarios-that-do-not-exist)
  - `Comments` | `frontend.public_interface`
- [AUD-0056-F05: Finalization docs name a test-only wrapper as the production producer](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f05-finalization-docs-name-a-test-only-wrapper-as-the-production-producer)
  - `Comments` | `frontend.public_interface`
- [AUD-0056-F06: Export and declaration projection docs misdescribe their code](./audits/open_audits/AUD-0056-public-interface-comments.md#aud-0056-f06-export-and-declaration-projection-docs-misdescribe-their-code)
  - `Comments` | `frontend.public_interface`

- [AUD-0057-F01: The inner expression dispatcher keeps unreachable producer arms, two dead helpers and a copied error-typed branch](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f01-the-inner-expression-dispatcher-keeps-unreachable-producer-arms-two-dead-helpers-and-a-copied-error-typed-branch)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F02: `some(value)` construction is hand-built in four places, and each interns the field name again](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f02-somevalue-construction-is-hand-built-in-four-places-and-each-interns-the-field-name-again)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F03: Value-join scaffolding has parallel copies of result-local allocation and place-to-value materialisation](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f03-value-join-scaffolding-has-parallel-copies-of-result-local-allocation-and-place-to-value-materialisation)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F04: `HirBuilder::region_index_by_id` is write-only state](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f04-hirbuilderregion_index_by_id-is-write-only-state)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F05: Pure forwarding layers and a constant-argument mapper remain in the lowering dispatch](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f05-pure-forwarding-layers-and-a-constant-argument-mapper-remain-in-the-lowering-dispatch)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F06: Nominal struct and choice ID resolution by type is implemented three times each, and the generic registrars carry unused parameters](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f06-nominal-struct-and-choice-id-resolution-by-type-is-implemented-three-times-each-and-the-generic-registrars-carry-unused-parameters)
  - `Redundancy` | `frontend.hir.lowering`
- [AUD-0057-F07: Named-local registration is hand-copied four times and the copies register different side-table facts](./audits/open_audits/AUD-0057-hir-lowering-redundancy.md#aud-0057-f07-named-local-registration-is-hand-copied-four-times-and-the-copies-register-different-side-table-facts)
  - `Redundancy` | `frontend.hir.lowering`

- [AUD-0058-F01: Field projection resolution scans every registered field in the module](./audits/open_audits/AUD-0058-hir-lowering-performance.md#aud-0058-f01-field-projection-resolution-scans-every-registered-field-in-the-module)
  - `Performance` | `frontend.hir.lowering`
- [AUD-0058-F02: Selected-evidence projection reverse-scans the function-name map for every function](./audits/open_audits/AUD-0058-hir-lowering-performance.md#aud-0058-f02-selected-evidence-projection-reverse-scans-the-function-name-map-for-every-function)
  - `Performance` | `frontend.hir.lowering`
- [AUD-0058-F03: Loop block pruning rescans all module blocks and reindexes every later block](./audits/open_audits/AUD-0058-hir-lowering-performance.md#aud-0058-f03-loop-block-pruning-rescans-all-module-blocks-and-reindexes-every-later-block)
  - `Performance` | `frontend.hir.lowering`
- [AUD-0058-F04: The current-block-need scan re-walks subtrees an ancestor scan already cleared](./audits/open_audits/AUD-0058-hir-lowering-performance.md#aud-0058-f04-the-current-block-need-scan-re-walks-subtrees-an-ancestor-scan-already-cleared)
  - `Performance` | `frontend.hir.lowering`
- [AUD-0058-F05: The builtin `Error` TypeId is re-resolved through path interning on every checked operation](./audits/open_audits/AUD-0058-hir-lowering-performance.md#aud-0058-f05-the-builtin-error-typeid-is-re-resolved-through-path-interning-on-every-checked-operation)
  - `Performance` | `frontend.hir.lowering`

- [AUD-0059-F01: Statement result destinations are re-enumerated by hand in four places beside `for_each_statement_result`](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f01-statement-result-destinations-are-re-enumerated-by-hand-in-four-places-beside-for_each_statement_result)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F02: The fast-use ledger witness is selected twice with different rules, and verification maps provenance to reasons a second time](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f02-the-fast-use-ledger-witness-is-selected-twice-with-different-rules-and-verification-maps-provenance-to-reasons-a-second-time)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F03: `LeafFacts` stores a deconstructed copy of `ConstraintCalleeFacts` and rebuilds it on every resolution](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f03-leaffacts-stores-a-deconstructed-copy-of-constraintcalleefacts-and-rebuilds-it-on-every-resolution)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F04: Region fast-call selection re-enumerates call sites and uses a second terminator-span attribution rule](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f04-region-fast-call-selection-re-enumerates-call-sites-and-uses-a-second-terminator-span-attribution-rule)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F05: Parallel predicate and witness-kind forms in `constraint_facts`](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f05-parallel-predicate-and-witness-kind-forms-in-constraint_facts)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F06: The HIR validator re-checks or rebuilds facts that earlier passes already established](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f06-the-hir-validator-re-checks-or-rebuilds-facts-that-earlier-passes-already-established)
  - `Redundancy` | `frontend.hir.validation_constraints`
- [AUD-0059-F07: `FormatFloat` and `ValidateFloat` validation is split across two near-identical helpers](./audits/open_audits/AUD-0059-hir-validation-constraints-redundancy.md#aud-0059-f07-formatfloat-and-validatefloat-validation-is-split-across-two-near-identical-helpers)
  - `Redundancy` | `frontend.hir.validation_constraints`

- [AUD-0060-F01: `validate_numeric_result_local` takes a `failure_mode` it never validates](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f01-validate_numeric_result_local-takes-a-failure_mode-it-never-validates)
  - `Style` | `frontend.hir.validation_constraints`
- [AUD-0060-F02: Local and field type lookups re-test presence already enforced, leaving unreachable error branches](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f02-local-and-field-type-lookups-re-test-presence-already-enforced-leaving-unreachable-error-branches)
  - `Style` | `frontend.hir.validation_constraints`
- [AUD-0060-F03: Unexplained panicking lookups in the validator's call-operand and dominance passes](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f03-unexplained-panicking-lookups-in-the-validators-call-operand-and-dominance-passes)
  - `Style` | `frontend.hir.validation_constraints`
- [AUD-0060-F04: Long inline `crate::...` paths in signatures and patterns despite the import rule](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f04-long-inline-crate-paths-in-signatures-and-patterns-despite-the-import-rule)
  - `Style` | `frontend.hir.validation_constraints`
- [AUD-0060-F05: Large inline test modules in `proof.rs` and `constraint_verification.rs`](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f05-large-inline-test-modules-in-proofrs-and-constraint_verificationrs)
  - `Style` | `frontend.hir.validation_constraints`
- [AUD-0060-F06: Owning-function lookup is an inline linear scan repeated in six places](./audits/open_audits/AUD-0060-hir-validation-constraints-style.md#aud-0060-f06-owning-function-lookup-is-an-inline-linear-scan-repeated-in-six-places)
  - `Style` | `frontend.hir.validation_constraints`

- [AUD-0061-F01: The selected-source retention tail is hand-written at eight sites with three divergent pending-builder policies](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f01-the-selected-source-retention-tail-is-hand-written-at-eight-sites-with-three-divergent-pending-builder-policies)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F02: The probe-only frozen-render retention tuple is threaded through report freezing and discarded by its only caller](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f02-the-probe-only-frozen-render-retention-tuple-is-threaded-through-report-freezing-and-discarded-by-its-only-caller)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F03: The fixed-project-fact lane and most `EffectiveProjectFieldKind` payloads are built but never read in production](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f03-the-fixed-project-fact-lane-and-most-effectiveprojectfieldkind-payloads-are-built-but-never-read-in-production)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F04: Two `BoundaryAccumulator` operations are re-implemented by their callers](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f04-two-boundaryaccumulator-operations-are-re-implemented-by-their-callers)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F05: The boundary completion proof reruns up to three times and one invariant is enforced in two lanes](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f05-the-boundary-completion-proof-reruns-up-to-three-times-and-one-invariant-is-enforced-in-two-lanes)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F06: Route-collision failure plumbing repeats one conversion three times and one leftover-request tail three times](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f06-route-collision-failure-plumbing-repeats-one-conversion-three-times-and-one-leftover-request-tail-three-times)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F07: The source-owner finish-and-pair tail is written out four times](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f07-the-source-owner-finish-and-pair-tail-is-written-out-four-times)
  - `Redundancy` | `build.stage0.compilation`
- [AUD-0061-F08: Three no-op constructs survive in boundary tails](./audits/open_audits/AUD-0061-stage0-compilation-redundancy.md#aud-0061-f08-three-no-op-constructs-survive-in-boundary-tails)
  - `Redundancy` | `build.stage0.compilation`

- [AUD-0062-F01: `compilation.rs` is a 3549-line parent that holds the source-package lane, collision cleanup and publication, and its header names none of them](./audits/open_audits/AUD-0062-stage0-compilation-style.md#aud-0062-f01-compilationrs-is-a-3549-line-parent-that-holds-the-source-package-lane-collision-cleanup-and-publication-and-its-header-names-none-of-them)
  - `Style` | `build.stage0.compilation`
- [AUD-0062-F02: The two frontend orchestrators are 550 to 590-line functions built around immediately invoked closures](./audits/open_audits/AUD-0062-stage0-compilation-style.md#aud-0062-f02-the-two-frontend-orchestrators-are-550-to-590-line-functions-built-around-immediately-invoked-closures)
  - `Style` | `build.stage0.compilation`
- [AUD-0062-F03: Module compilation calls are written twice under `cfg(feature = "timers")`, around a 14-argument signature with six coupled `Option` overrides](./audits/open_audits/AUD-0062-stage0-compilation-style.md#aud-0062-f03-module-compilation-calls-are-written-twice-under-cfgfeature--timers-around-a-14-argument-signature-with-six-coupled-option-overrides)
  - `Style` | `build.stage0.compilation`
- [AUD-0062-F04: Context constructors and the publication tail reintroduce the positional lists their types were meant to remove](./audits/open_audits/AUD-0062-stage0-compilation-style.md#aud-0062-f04-context-constructors-and-the-publication-tail-reintroduce-the-positional-lists-their-types-were-meant-to-remove)
  - `Style` | `build.stage0.compilation`
- [AUD-0062-F05: Long crate paths are spelled inline throughout the area, and rustfmt leaves several of them as single over-long lines](./audits/open_audits/AUD-0062-stage0-compilation-style.md#aud-0062-f05-long-crate-paths-are-spelled-inline-throughout-the-area-and-rustfmt-leaves-several-of-them-as-single-over-long-lines)
  - `Style` | `build.stage0.compilation`

- [AUD-0063-F01: The staged-text take restores an entry that the resulting fault always clears](./audits/open_audits/AUD-0063-lappet-redundancy.md#aud-0063-f01-the-staged-text-take-restores-an-entry-that-the-resulting-fault-always-clears)
  - `Redundancy` | `crates.lappet`
- [AUD-0063-F02: The instance-kind thread bound is written out in three parallel mechanisms](./audits/open_audits/AUD-0063-lappet-redundancy.md#aud-0063-f02-the-instance-kind-thread-bound-is-written-out-in-three-parallel-mechanisms)
  - `Redundancy` | `crates.lappet`

- [AUD-0064-F01: Raw host functions take seven positional parameters, five of them pieces of one store view](./audits/open_audits/AUD-0064-lappet-style.md#aud-0064-f01-raw-host-functions-take-seven-positional-parameters-five-of-them-pieces-of-one-store-view)
  - `Style` | `crates.lappet`
- [AUD-0064-F02: One `StagingError` enum spans stage and take, forcing unreachable mappings](./audits/open_audits/AUD-0064-lappet-style.md#aud-0064-f02-one-stagingerror-enum-spans-stage-and-take-forcing-unreachable-mappings)
  - `Style` | `crates.lappet`

## Accepted

None.

## In progress

None.

## Blocked

None.
