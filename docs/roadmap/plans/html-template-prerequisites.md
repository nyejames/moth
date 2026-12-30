# HTML template prerequisites

**Goal:** Qualify the ordinary Moth template model for the accepted Core HTML
and CSS v1 surface. Complete HTML escaping and resolve the relevant compiler
gaps before the package expansion starts.

| Status | Current slice | Blockers | Next action |
| --- | --- | --- | --- |
| Phase 2 in progress | `.mtf` outer-body Markdown cutover | Combined documentation qualification and remaining template correctness | Complete remaining Phase 2 template and publication controls before package qualification |

This is a compiler and builder prerequisite, not a package implementation
plan. The [package inventory](packages/html.md) supplies the intended
receivers and examples. Leave the existing package exports unchanged during
this work. The package programme stays paused until explicitly activated.

The syntax cutover and typed value slots are prerequisites already delivered
on the current Alpha compiler, not work to repeat. Reuse the existing AST/TIR
owners, portable template publication and builder output planning. Do not
introduce HTML-specific slot semantics, another rendering pipeline, a
package-local escaper or an interim spelling for `type`. Final qualification
checks the delivered generated-route selectors and the released `type` name.

HTML-JS is the required runtime target for package activation. HTML-Wasm
is experimental. Qualify its supported static paths and record its existing
runtime limitations against the progress matrix. Missing experimental
runtime support does not block package implementation or completion. It
blocks claims of full support on that backend and remains owned by the
shared backend roadmap.

## Authorities and baseline

Read `AGENTS.md`, the
[template slot reference](../../docs/templates/template-slots.mtf),
[slot loop reference](../../docs/templates/slot-loops.mtf),
[formatter reference](../../docs/template-directives/formatters.mtf),
[template scope](../../docs/moth-templates/template-scope.mtf),
[value slot design](../../template-value-slots-design.md),
[compiler design](../../compiler-design-overview.md),
[build system design](../../build-system-design.md),
[bug queue](../../bug-reports.md) and
[progress matrix](../../docs/progress/@entry.moth).
Use the canonical testing and validation authorities. Record the active
revision and commands in untracked working notes, not this plan.

Start from the existing integration owners
`template_value_predicate_facade`,
`template_value_predicate_facade_runtime` and
`template_value_slot_application`. They establish static and HTML-JS
paths for typed values, optional attributes and imported composition.
They do not establish complete escaping, the new package inventory or
runtime HTML-Wasm support.

## Phase 1 - complete HTML escaping

**Hard activation gate.** The formatter now encodes composed output on both
static HTML targets and at runtime on HTML-JS. This closes the escaping
prerequisite only. The package migration remains paused.

### Contract

- Encode ampersands, angle brackets, double quotes and apostrophes exactly
  once per application, over the complete composed text of that application,
  not only its literal fragments. Preserve all other characters and
  contribution order. An intentionally nested escape is a separate authored
  application and therefore legitimately applies again. Do not treat existing
  entity spellings as already safe or introduce heuristic entity decoding.
- Apply the same rule to literals, ordinary interpolations, typed and
  collecting slots, optional captures, nested completed wrappers and selected
  branches and loops. Preserve the normal evaluation order and the
  once-per-supply rule. Encoding adds no implicit evaluation to selected-away
  content or guard-only arguments.
- A reference to a resource or generated route remains a structural
  `String` anchor through composition, publication and escaping. Encode its
  final URL in the observing output context when placement resolves it.
  Don't escape the source path as a substitute for the URL. Don't force
  early character observation, discard identity, duplicate publication or
  emit unresolved anchor text. Preserve ordinary resource tracking.
- Keep explicit nested formatters local. In particular, an explicitly
  rendered HTML or Markdown child contributes its *rendered text* to the
  enclosing escape operation. An ordinary markup body's trusted content
  does not get escaped implicitly outside that operation.
- This is text and quoted HTML attribute encoding, not URL validation,
  HTML sanitisation, JavaScript-string escaping or CSS sanitisation.
  Encoding a style value for a quoted HTML attribute doesn't replace
  CSS validation. Raw trusted attribute fragments stay outside the escaper.

Reuse the current template/formatter ownership and deferred text rendering
mechanism. Trace literal, constant, published, runtime and placement paths
before selecting representation changes. Preserve one semantic transformation
through lowering and final output, with no second reparse or ad hoc
builder/package re-encoding. If the existing ownership cannot express that
contract, settle the smallest shared representation change with the compiler
owner before continuing.

### Acceptance checks

- [x] Assert exact encoded text for every sensitive character, including
  empty text, Unicode, strings resembling HTML entities and a deliberately
  nested escape application. Use mixed literal/interpolated text and child
  output, not five disconnected tests that only cover literal text.
- [x] Compare a local const wrapper with an imported/re-exported wrapper
  containing an escaped typed positional value, typed optional value capture
  and a collecting class/style value. Verify absent and present-empty
  attributes and repeated style contributions. Check literal versus
  runtime values and side-effectful supplies without duplicated evaluation.
- [x] Cover ordinary text bodies, image alternatives, option labels,
  textarea bodies, form values, and CSS containing quoted strings.
  Verify that the HTML-decoded value matches the original text and trusted
  markup bodies remain markup.
- [x] Use the same deferred resource in an escaped URL on two page depths,
  with multiple anchors in a composed `srcset` and a site-root/generated
  route URL. Assert resolved, correctly encoded URLs, correct resource
  artifacts and no double encoding. Check both constant output and
  resource-bearing runtime text.
- [x] Verify the same plain-text cases in `.moth` and `.mtf`, including
  explicit `$md`, `$raw`, `$html` and nested formatters. Separate the
  implicit Markdown issue in Phase 2 from the escape transformation.
- [x] Publish the delivered contract in the formatter reference and report
  exact target support in the compiler progress matrix. The hard gate
  remains open if complete escaping is unavailable for static composition
  or HTML-JS runtime output. Missing experimental runtime lowering is
  tracked separately, not a reason to weaken the escaping contract.

## Phase 2 - resolve relevant template correctness and composition gaps

The existing bug queue lists concrete failures in template applications.
Reproduce each on the activation tree. A stale report can close only with
current regression evidence, not an assumption that the syntax migration
fixed it. Root-cause fixes belong to the corresponding compiler owner.

| Known issue | Required resolution before activation |
| --- | --- |
| [Imported body inserts skip checks on selected-away content](../../bug-reports.md#imported-body-inserts-skip-checks-on-content-that-control-flow-selected-away) | Local/imported parity for type checking, guard keys, nested slot loops and selected-away content without evaluating it. |
| [An untyped slot in an annotated insert changes type once imported](../../bug-reports.md#an-untyped-slot-in-an-annotated-insert-changes-type-once-imported) | Agree the receiving type contract and preserve it through publication. Assert matching output and diagnostics. |
| [Selected-away text supplies skip compile-time evaluation](../../bug-reports.md#selected-away-text-supplies-skip-compile-time-evaluation) | Resolve evaluation of unused text supplies against the once-per-supply and guard-only rules. Qualify consistent runtime and const behaviour, including mandatory validation. |
| [An inline empty list supplies one empty item to an ordered String slot](../../bug-reports.md#an-inline-empty-list-supplies-one-empty-item-to-an-ordered-string-slot) | Fix silent wrong output. Empty list supplies no cell or row, explicit empty text supplies one. Cover head, body, named, local, imported and runtime forms. |
| [A constant slot loop nested in an open application crashes in a function](../../bug-reports.md#a-constant-slot-loop-nested-in-an-open-application-crashes-in-a-function) | Remove the compiler bug and prove the expected nested output. |
| [A constant refuses a nested slot loop which a function accepts](../../bug-reports.md#a-constant-refuses-a-nested-slot-loop-which-a-function-accepts) | Restore constant/runtime parity for nested captures and inserts. |
| [An untyped const template refuses a loop over untyped numbers](../../bug-reports.md#an-untyped-const-template-refuses-a-loop-over-untyped-numbers) | Fix or qualify the receiver/inference contract and diagnostic. Exercise ordinary const template loops used for data-driven markup. |

Also reproduce the reported cross-import wrapper/insert failure (an imported
wrapper rejects an immediate `[in style, flex]` contribution that works
with the same declaration in its own file). The user's original
`tmp/slots_bug` repro was not accessible at the inspected published
revision. Obtain it when available or reconstruct the small
local/imported comparison. Treat disagreement as a blocker even when other
facade cases pass.

Check the following related bug reports for applicability to the accepted
surface. If a case intersects it, fix it before activation and add a
regression at its owning layer. Otherwise record concrete evidence and the
reason it is outside this scope. Do not move unrelated generic, map,
fixed-capacity or memory research work into this plan:

- [Receiver-dependent template operands need an operand draft](../../bug-reports.md#receiver-dependent-template-operands-need-an-operand-draft)
  and [generic constructor arguments ignore a wrapper slot's receiving type](../../bug-reports.md#generic-constructor-arguments-ignore-a-wrapper-slots-receiving-type).
  Check contextual typing of whole values, empty lists and ordinary
  numeric literals. No generic constructor API is required by Core HTML.
- [Captured open wrappers keep no declaration sites](../../bug-reports.md#captured-open-wrappers-keep-no-declaration-sites).
  Check donor labels in re-export, projection and relevant frozen contexts.
- [A const function skips the bound of a value slot nothing reads](../../bug-reports.md#a-const-function-skips-the-bound-of-a-value-slot-nothing-reads)
  and [a splice inside a collection literal hides a loop's length](../../bug-reports.md#a-splice-inside-a-collection-literal-hides-a-loops-length).
  Fixed-capacity slots are not part of the package inventory but must not
  leak incorrect typing or bounds into its growable text inputs.
- [Runtime borrow validation slows sharply with nested ordered constructions](../../bug-reports.md#runtime-borrow-validation-slows-sharply-with-nested-ordered-constructions)
  and [repeated reads of a wide runtime template take longer during AST emission](../../bug-reports.md#repeated-reads-of-a-wide-runtime-template-take-longer-during-ast-emission).
  Measure representative increasingly wide and nested pages, including
  repeated rows and ordinary loops. Apply the existing performance
  authorities. Investigate and improve any blocking regression rather
  than designing the packages around pathological compiler work.

### Qualification checks

- [ ] Stored Boolean and text inserts, aliases and projected grouped
  CSS constants work through real imports, facade re-exports, nested
  applications, namespace access and the flat `.mtf` prelude. An insert
  always targets the immediate receiving element. A completed
  `style_text` result embedded in a stored insert preserves source order.
  No structural helper escapes as a runtime value.
- [ ] Typed scalar attributes reject missing required values, duplicate
  supplies, wrong types, text in numeric slots and unknown keys with
  useful authored and donor locations. A Boolean false and explicit
  `none` omit the attribute. A present empty text emits `=""`.
  Optional captures work with nested formatters. A computed value is
  evaluated once across repeated reads and predicates.
- [ ] Declaring a typed default alternative requires one value. Accept
  a plain body literal, a whole String and an explicitly empty String.
  Reject an omitted alternative and multiple supplies. Preserve multiple
  pieces in an explicitly grouped String. Render an intentionally supplied
  markup String as escaped text, not as an HTML child. Don't infer trust
  or intent from the contents of a String.
- [x] Qualify the `.mtf` outer-body Markdown compiler cutover and standalone
  documentation output below. Qualify combined output after integration.
- [ ] Test the literal table, repeated row/cell wrappers, empty-list and
  empty-string distinctions, first-position routing, ordinary template
  loops inside markup, nested slot loops over distinct slots and repeated
  styles. Use only supported direct slot-loop field reads and Boolean
  tests. Computed slot-loop conditions, calls, dynamic steps and per-item
  subloops are outside the accepted v1 shape. If the accepted examples
  require one unintentionally, simplify the wrapper or block on the
  corresponding shared language capability rather than bypassing it.
- [ ] Scan the complete current bug queue and progress matrix at activation
  for additional relevant gaps, including new publication and placement
  findings. Capture any missing repros in the bug queue. All unresolved
  correctness or diagnostic blockers on the required supported paths stop
  package activation. Known experimental backend limitations are recorded
  separately. No silent workarounds, support claims or blanket waiver.

### `.mtf` outer-body Markdown cutover

Only the synthetic outer `content` body is implicitly `$md`. Every authored
template uses ordinary `.moth` formatting and receiving rules, including
guards and slot loops, even under an explicit formatter. Explicit `$md`
formats its own body. Keep `in`, whole values, typed slots and escaping
unchanged. Don't change renderers, prelude scope or package exports.

1. In AST template construction, keep the synthetic entry's virtual formatter
   and donor close policy. Delete the nested default, its parser state and
   its receiver-inference exception.
2. Review tracked `.mtf` sources and embedded fixtures. Keep top-level prose
   and listings intact. Use explicit `$md` where existing Markdown output is
   intended, not on plain text, typed values, CSS or trusted markup merely
   because they occur in `.mtf`. Carry the rule into the canonical references
   and future Core HTML/CSS examples.
3. Compare identical authored fragments in `.moth` and `.mtf` against
   independent literal HTML expectations. Include unformatted and explicitly
   formatted bodies, guards, slot loops, typed text and composed escaping.
   Rerun existing table, formatter and resource/link controls.
4. Align shared and host highlighting with the same root and local
   formatter boundaries, retaining the separate editor-only Markdown
   presentation for structured comments. Compare fresh and incremental
   captures after removing `$md` from a guard and a slot loop. Restage
   generated editor assets and run the native, Wasm and supported host
   gates; record any host gate that the precommit checkout cannot run.
5. Build the baseline and candidate documentation with their matching
   compilers and identical project paths/settings. Compare generated HTML
   byte for byte and review changed routes, link targets, IDs, tables and
   listings. Name deliberate differences; unexplained differences block
   acceptance. Keep outputs and commands in `tmp/`. Repeat the output
   comparison on the eventual combined tree. Run validation only while
   holding the shared slot.

## Phase 3 - name, route and backend coverage

- [ ] Verify the delivered lexical inventory permits every HTML and CSS
  facade root, group field, bare attribute key and marker in the accepted
  inventory, including `select`, `checked` and the released `type` name.
  Check the actual compiler and shared Moth/MON word inventory before
  closing the gate.
- [ ] Verify the generated-route and tracked-resource capabilities.
  Route a typed URL directly into a link, preserve the origin and the
  observing page context and assert that a generated child page is
  reachable independently of JavaScript. For example, a qualification
  fixture can use the planned package-equivalent local link wrapper
  with the generated-route acceptance scenario:

  ```moth
  @builder/web/site Route

  link #String = [$html:<a href="[$escape_html:[from 1 String]]">[from]</a>]

  posts #= @posts/*.mtf::File(Content)

  [loop posts |post|:
      [link, @::(post.metadata.stem):[post.metadata.stem]]
  ]

  [in routes, loop posts |post|:
      [if post.content is |article_content|:
          [Route::Page(
              path = post.metadata.stem,
              title = post.metadata.stem,
              body = article_content,
          )]
      ]
  ]
  ```

  Use controlled safe stems in this example. Qualify escaping of arbitrary
  link text separately. Verify supported file selection and route syntax
  against the delivered route authority, rather than assuming roadmap
  examples have shipped.
- [ ] Establish exact static output parity on the supported paths of
  HTML-JS and experimental HTML-Wasm. Execute runtime value slots,
  predicates, collecting styles and slot loops on HTML-JS as a hard
  prerequisite. HTML-Wasm currently rejects runtime predicates/value
  slots and runtime collections (see the progress matrix and
  `template_value_predicate_facade_runtime`). Assert the intended target
  diagnostics for unsupported shapes and record coverage accurately.
  Those runtime limitations do not block the package slice. Resolve them
  through shared backend work before claiming corresponding runtime
  support on HTML-Wasm. Do not add a package workaround or mark an
  unsupported target path green.
- [ ] Check the combined facade/prelude inventory against real Moth
  documentation and representative sites. Existing names and aliases
  can become no-shadowing conflicts when the new prelude is installed.
  Inventory affected consumers and retired names, and qualify representative
  local and imported wrappers and projected inserts in scratch fixtures.
  Resolve compiler defects exposed by these probes. Record remaining
  consumer migration work for the package slice. Do not implement the
  entire new facade or migrate all consumers before activation.

## Completion

Review the gate against the full accepted inventory, not just a small
selection of successful examples. Reuse or extend existing integration
owners with exact output, targeted diagnostics and artifact assertions.
Add new cases only for distinct contracts. Run the affected backend and
documentation lanes and integration checkpoints under the validation
authority, then the full gate before merging.

All activation-gating items must pass before package work begins. If an
accepted contract, required static path or HTML-JS runtime capability is
missing or incorrect, leave the gate blocked and name the owning compiler
work. Record experimentally unsupported runtime paths as target limitations,
not activation blockers. Report exact evidence and unrun checks. Do not
close the gate based on documentation examples or successful compilation
alone.

On delivery update the canonical language, compiler/build references as
needed, progress matrices and bug queue. Remove this completed plan and
roadmap entry under the normal plan lifecycle. The living package plan
retains the requirement to consume the delivered capabilities and validate
the package migration.
